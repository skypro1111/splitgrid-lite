package dev.splitgrid.remote

import dev.splitgrid.remote.ui.components.buildMarkdownAnnotatedString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.MdBlock
import uniffi.sg_remote_core.PushPlatform
import uniffi.sg_remote_core.PushRoute
import uniffi.sg_remote_core.RelayTarget
import uniffi.sg_remote_core.ViewStore
import uniffi.sg_remote_core.attachmentPrompt
import uniffi.sg_remote_core.authUserDisplay
import uniffi.sg_remote_core.AuthUser
import uniffi.sg_remote_core.buildAuthorizeUrl
import uniffi.sg_remote_core.codeFromCallback
import uniffi.sg_remote_core.coreVersion
import uniffi.sg_remote_core.decodePushAnswer
import uniffi.sg_remote_core.decodeToViewer
import uniffi.sg_remote_core.decodeUploadAnswer
import uniffi.sg_remote_core.encodePushDeviceRegister
import uniffi.sg_remote_core.encodePushMute
import uniffi.sg_remote_core.encodePushMuteAll
import uniffi.sg_remote_core.filterCommands
import uniffi.sg_remote_core.generatePkce
import uniffi.sg_remote_core.markdownBlocks
import uniffi.sg_remote_core.markdownInline
import uniffi.sg_remote_core.muteSetDecode
import uniffi.sg_remote_core.muteSetEncode
import uniffi.sg_remote_core.muteSetSetAll
import uniffi.sg_remote_core.muteSetSetWorkspace
import uniffi.sg_remote_core.muteSetWorkspaceMuted
import uniffi.sg_remote_core.MuteSet
import uniffi.sg_remote_core.ToViewer
import uniffi.sg_remote_core.pastedText
import uniffi.sg_remote_core.PastedText
import uniffi.sg_remote_core.relaySocketUrl
import uniffi.sg_remote_core.relayTarget
import uniffi.sg_remote_core.slashQuery
import uniffi.sg_remote_core.SlashCommand
import uniffi.sg_remote_core.uploadUrl

class CoreIntegrationTest {

    @Test
    fun coreVersionAndRelayTargetResolution() {
        assertTrue(coreVersion().isNotBlank())
        val prod = relayTarget("https://stream.splitgrid.dev", devMode = false)
        assertTrue(prod is RelayTarget.Authenticated)
        assertEquals("wss://stream.splitgrid.dev/ws/viewer", relaySocketUrl(prod))

        val dev = relayTarget("http://localhost:3123", devMode = true)
        assertTrue(dev is RelayTarget.Dev)
        assertEquals("ws://localhost:3123/ws/viewer", relaySocketUrl(dev))
    }

    @Test
    fun authPkceAuthorizeAndCallbackRoundTrip() {
        val pkce = generatePkce()
        val authUrl = buildAuthorizeUrl(null, "splitgrid://callback", pkce)
        assertTrue(authUrl.contains("code_challenge="))
        assertTrue(authUrl.contains("redirect_uri=splitgrid%3A%2F%2Fcallback"))

        val code = codeFromCallback(
            "splitgrid://callback?code=auth_code_123&state=${pkce.state}",
            pkce,
            "splitgrid://callback",
        )
        assertEquals("auth_code_123", code)

        val user = AuthUser(id = "u1", email = "ada@example.com", firstName = "Ada", lastName = "Lovelace")
        assertEquals("Ada Lovelace <ada@example.com>", authUserDisplay(user))
    }

    @Test
    fun viewStoreAppliesSnapshotSessionsOutdatedAndTermData() {
        val store = ViewStore()
        store.setStatus(ConnStatus.OPEN)

        val snapJson = """
            {
              "t": "snapshot",
              "producers": [
                {
                  "producerId": "dev1:env1",
                  "deviceId": "dev1",
                  "deviceName": "MacBook Pro",
                  "envId": "env1",
                  "envName": "Work",
                  "v": 1,
                  "online": true,
                  "control": true,
                  "workspaces": [],
                  "sessions": []
                }
              ]
            }
        """.trimIndent()
        val snapRes = store.applyFrame(snapJson)
        assertTrue(snapRes.decoded)

        // v=1 producer should be surfaced as outdated.
        val outdated = store.outdatedProducers()
        assertEquals(1, outdated.size)
        assertEquals("dev1:env1", outdated[0].producerId)

        // TermData frame should surface directly in FrameResult.termData with decoded bytes.
        val termJson = """
            {
              "t": "termData",
              "producerId": "dev1:env1",
              "paneId": "ssh-1",
              "reset": true,
              "cols": 80,
              "rows": 24,
              "data": "aGVsbG8="
            }
        """.trimIndent()
        val termRes = store.applyFrame(termJson)
        assertTrue(termRes.decoded)
        val td = termRes.termData
        assertNotNull(td)
        assertEquals("ssh-1", td!!.paneId)
        assertTrue(td.reset)
        assertEquals("hello", String(td.data, Charsets.UTF_8))

        // Export and restore ViewCache round-trip.
        val cacheBytes = store.exportCache("wss://stream.splitgrid.dev/ws/viewer\nuser:u1", 1_700_000_000_000.0)
        assertNotNull(cacheBytes)
        val restored = ViewStore()
        assertTrue(restored.restoreCache(cacheBytes!!, "wss://stream.splitgrid.dev/ws/viewer\nuser:u1", 1_700_000_001_000.0))
        assertEquals(1, restored.producers().size)
        assertFalse(restored.producers()[0].online)
    }

    @Test
    fun pushFcmEncodingAndMuteSetRoundTrip() {
        val regBody = encodePushDeviceRegister("fcm_tok_12345678901234567890", PushPlatform.FCM, null)
        assertTrue(regBody.contains("\"platform\":\"fcm\""))
        assertTrue(regBody.contains("\"token\":\"fcm_tok_12345678901234567890\""))

        val muteBody = encodePushMute("workspace", "dev1:env1", "ws1", true)
        assertTrue(muteBody.contains("\"kind\":\"workspace\""))
        assertTrue(muteBody.contains("\"muted\":true"))

        val muteAllBody = encodePushMuteAll(true)
        assertEquals("""{"kind":"all","muted":true}""", muteAllBody)
        assertEquals("""{"kind":"all","muted":false}""", encodePushMuteAll(false))

        val ans = decodePushAnswer("""{"native":{"available":true,"devices":1},"route":"native","mutes":{"all":true,"workspaces":[{"producerId":"dev1:env1","workspaceId":"ws1"}],"sessions":[]}}""")
        assertNotNull(ans)
        assertEquals(PushRoute.NATIVE, ans!!.route)
        assertTrue(ans.relayPushes)
        assertTrue(ans.mutes!!.all)

        val m0 = MuteSet(all = false, workspaces = emptyList(), sessions = emptyList())
        val m1 = muteSetSetWorkspace(m0, "dev1:env1", "ws1", true)
        assertTrue(muteSetWorkspaceMuted(m1, "dev1:env1", "ws1"))
        val mAll = muteSetSetAll(m1, true)
        assertTrue(mAll.all)
        val decoded = muteSetDecode(muteSetEncode(mAll))
        assertEquals(mAll, decoded)

        // Legacy cached JSON without `all` defaults to `all = false`.
        val legacyDecoded = muteSetDecode("""{"workspaces":[{"producerId":"dev1:env1","workspaceId":"ws1"}],"sessions":[]}""")
        assertEquals(m1, legacyDecoded)
        assertFalse(legacyDecoded!!.all)

        // Live WebSocket `ToViewer.Mutes` frame decoding and ViewStore sync.
        val mutesJson = """{"t":"mutes","all":true,"workspaces":[{"producerId":"dev1:env1","workspaceId":"ws1"}],"sessions":[]}"""
        val decodedFrame = decodeToViewer(mutesJson)
        assertTrue(decodedFrame is ToViewer.Mutes)
        assertEquals(mAll, (decodedFrame as ToViewer.Mutes).mutes)

        val store = ViewStore()
        store.setStatus(ConnStatus.OPEN)
        store.applyFrame(
            """{"t":"snapshot","producers":[{"producerId":"dev1:env1","deviceId":"dev1","deviceName":"Mac","envId":"env1","envName":"Work","online":true,"control":true,"workspaces":[],"sessions":[{"id":"s1","paneId":"p1","workspaceId":"ws2","agent":"claude","state":"working","startedAt":1,"updatedAt":1}]}]}""",
        )
        val mutesRes = store.applyFrame(mutesJson)
        assertTrue(mutesRes.decoded)
        assertEquals(mAll, mutesRes.mutesUpdated)
        assertEquals(mAll, store.mutes())
        assertTrue(store.isSessionMuted("dev1:env1", "s1"))

        // With `mutes.all == true`, an alert on an unmuted session still has `shouldNotify == false`.
        val doneRes = store.applyFrame(
            """{"t":"fwd","producerId":"dev1:env1","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"ws2","agent":"claude","state":"done","startedAt":1,"updatedAt":2}}}""",
        )
        assertTrue(doneRes.decoded)
        assertNotNull(doneRes.alert)
        assertFalse(doneRes.shouldNotify)

        // Unmuting all via a live frame re-enables notifications.
        val unmuteRes = store.applyFrame("""{"t":"mutes","all":false,"workspaces":[],"sessions":[]}""")
        assertTrue(unmuteRes.decoded)
        assertEquals(m0, unmuteRes.mutesUpdated)
        assertFalse(store.isSessionMuted("dev1:env1", "s1"))
        val waitRes = store.applyFrame(
            """{"t":"fwd","producerId":"dev1:env1","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"ws2","agent":"claude","state":"waiting","startedAt":1,"updatedAt":3}}}""",
        )
        assertNotNull(waitRes.alert)
        assertTrue(waitRes.shouldNotify)
    }

    @Test
    fun markdownBlocksMathAndComposeAnnotatedString() {
        val md = """
            # Title

            Inline **bold** and `code` with math ${'$'}E = mc^2${'$'} and [link](https://splitgrid.dev).

            ${'$'}${'$'}
            \sum_{i=1}^{n} x_i
            ${'$'}${'$'}
        """.trimIndent()

        val blocks = markdownBlocks(md)
        assertTrue(blocks.any { it is MdBlock.Heading })
        val mathBlock = blocks.filterIsInstance<MdBlock.Math>().firstOrNull()
        assertNotNull(mathBlock)
        assertTrue(mathBlock!!.rendered.contains("∑"))

        val spans = markdownInline("Hello **world** `fn()` [site](https://splitgrid.dev)")
        val annotated = buildMarkdownAnnotatedString(spans)
        assertTrue(annotated.text.contains("Hello world fn() site"))
        assertEquals(1, annotated.getStringAnnotations("SG_URL", 0, annotated.length).size)
    }

    @Test
    fun slashCommandsAndAttachmentHelpers() {
        assertEquals("rev", slashQuery("/rev"))
        val cmds = listOf(
            SlashCommand("review", "Review diff", "builtin", null),
            SlashCommand("compact", "Compact context", "builtin", null),
        )
        val filtered = filterCommands(cmds, "rev")
        assertEquals(listOf("review"), filtered.map { it.name })

        val tgt = relayTarget("https://stream.splitgrid.dev", false)
        assertEquals(
            "https://stream.splitgrid.dev/api/upload?producer=p1&session=s1&ext=png",
            uploadUrl(tgt, "p1", "s1", "png"),
        )
        val parsed = decodeUploadAnswer("""{"path":"/tmp/uploads/a.png","size":1024}""".toByteArray())
        assertEquals("/tmp/uploads/a.png", parsed?.path)
        assertEquals("Check this\n\n[Attached: /tmp/uploads/a.png]", attachmentPrompt("Check this", listOf("/tmp/uploads/a.png")))

        val shortPaste = pastedText("hello")
        assertTrue(shortPaste is PastedText.Insert)
        val longPaste = pastedText("x".repeat(4500))
        assertTrue(longPaste is PastedText.Attach)
    }
}
