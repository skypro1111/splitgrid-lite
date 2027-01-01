import Foundation
import Testing
@testable import SplitGridKit

@Suite struct DecodingTests {
    @Test func decodesASnapshot() throws {
        let json = """
            {"t":"snapshot","producers":[{"producerId":"d:e","deviceId":"d","deviceName":"Mac","envId":"e","envName":"Env",
              "online":true,"control":true,"launchers":[{"cmd":"ccc","agent":"claude"}],
              "workspaces":[{"id":"w1","name":"W","cwd":"/src","active":true,"panes":[{"id":"p1","title":"P","sessionIds":["s1"]}]}],
              "sessions":[{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"waiting","startedAt":1,"updatedAt":2.5,
                "pending":{"kind":"permission","key":"k1","tool":"Bash","summary":"Bash: ls","options":[{"n":1,"label":"Yes"},{"n":2,"label":"No"}]},
                "tasks":[{"id":"t1","kind":"subagent","title":"x","state":"running","startedAt":5}],"extra":{"ignored":true}}],
              "commands":{"s1":[{"name":"compact","source":"builtin","args":"[instructions]"}]},
              "resumable":{"s1":[{"id":"r1","title":"Earlier","updatedAt":3,"prompts":2}]}}]}
            """
        guard case .snapshot(let ps)? = ToViewer.decode(json) else { Issue.record("not a snapshot"); return }
        let p = try #require(ps.first)
        #expect(p.launchers == [Launcher(cmd: "ccc", agent: "claude")])
        #expect(p.workspaces[0].active && p.workspaces[0].cwd == "/src")
        let s = p.sessions[0]
        #expect(s.updatedAt == 2.5)
        #expect(s.pending == .permission(key: "k1", tool: "Bash", summary: "Bash: ls", options: [PermissionOption(n: 1, label: "Yes"), PermissionOption(n: 2, label: "No")]))
        #expect(s.tasks?.first?.startedAt == 5)
        #expect(p.commands?["s1"]?.first?.args == "[instructions]")
        #expect(p.resumable?["s1"]?.first?.prompts == 2)
    }

    @Test func aBadSessionIsDroppedNotTheSnapshot() {
        let json = """
            {"t":"snapshot","producers":[{"producerId":"d:e","deviceId":"d","deviceName":"Mac","envId":"e","envName":"Env","online":true,"control":true,
              "workspaces":[{"id":"w1","name":"W","panes":[]},{"name":"no id"}],
              "sessions":[{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"working","startedAt":1,"updatedAt":1,"pending":null},
                          {"id":"s2"}]},
              {"nope":1}]}
            """
        guard case .snapshot(let ps)? = ToViewer.decode(json) else { Issue.record("not a snapshot"); return }
        #expect(ps.count == 1)
        #expect(ps[0].sessions.map(\.id) == ["s1"])
        #expect(ps[0].workspaces.map(\.id) == ["w1"])
    }

    @Test func catchFieldsReadAsNilWhenMalformed() {
        // `active` other than true, permission options out of range, a bad tasks list: dropped, the session kept.
        let s = """
            {"t":"fwd","producerId":"d:e","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"x","state":"brand-new",
              "startedAt":1,"updatedAt":1,"pending":{"kind":"permission","tool":"T","summary":"S","options":[{"n":12,"label":"bad"}]},
              "tasks":[{"id":"t1"}]}}}
            """
        guard case .fwd(_, .session(let sess))? = ToViewer.decode(s) else { Issue.record("not a session"); return }
        #expect(sess.state == "brand-new")
        #expect(sess.tasks == nil)
        #expect(sess.pending == .permission(key: nil, tool: "T", summary: "S", options: nil))

        let tree = #"{"t":"fwd","producerId":"d:e","msg":{"t":"tree","workspaces":[{"id":"w","name":"n","panes":[],"active":"yes"}]}}"#
        guard case .fwd(_, .tree(let ws))? = ToViewer.decode(tree) else { Issue.record("not a tree"); return }
        #expect(ws[0].active == false)

        let hello = #"{"t":"fwd","producerId":"d:e","msg":{"t":"hello","v":1,"producerId":"d:e","deviceId":"d","deviceName":"M","envId":"e","envName":"E","control":true,"launchers":"bad"}}"#
        guard case .fwd(_, .hello(let h))? = ToViewer.decode(hello) else { Issue.record("not a hello"); return }
        #expect(h.launchers == nil && h.control)

        let cmds = #"{"t":"fwd","producerId":"d:e","msg":{"t":"commands","sessionId":"s1","commands":[{"name":"a","source":"user"},{"name":""}],"resumable":[{"id":"x"}]}}"#
        guard case .fwd(_, .commands(_, let list, let resumable))? = ToViewer.decode(cmds) else { Issue.record("not commands"); return }
        #expect(list.map(\.name) == ["a"])
        #expect(resumable == nil)

        let result = #"{"t":"cmdResult","id":"c1","ok":true,"data":{"weird":1}}"#
        #expect(ToViewer.decode(result) == .cmdResult(id: "c1", ok: true, error: nil, data: nil))
    }

    @Test func anUnknownPendingKindReadsAsNoPending() {
        let s = #"{"t":"fwd","producerId":"d:e","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"waiting","startedAt":1,"updatedAt":1,"pending":{"kind":"telepathy"}}}}"#
        guard case .fwd(_, .session(let sess))? = ToViewer.decode(s) else { Issue.record("not a session"); return }
        #expect(sess.pending == nil)
    }

    @Test func unknownFramesAreIgnored() {
        #expect(ToViewer.decode(#"{"t":"future","x":1}"#) == nil)
        #expect(ToViewer.decode(#"{"t":"fwd","producerId":"d:e","msg":{"t":"future"}}"#) == nil)
        #expect(ToViewer.decode("not json") == nil)
        #expect(ToViewer.decode("[1,2]") == nil)
    }

    @Test func decodesItemsListingsAndQuestions() {
        let items = """
            {"t":"backlog","producerId":"d:e","sessionId":"s1","append":true,"items":[
              {"id":"a","seq":1,"kind":"tool_call","callId":"c","tool":{"name":"Bash","summary":"ls","input":{"command":"ls","n":[1,2.5,null,true]}}},
              {"id":"b","seq":2,"kind":"tool_result","callId":"c","isError":true,"text":"boom"},{"seq":3}]}
            """
        guard case .backlog(_, _, let list, let append)? = ToViewer.decode(items) else { Issue.record("not a backlog"); return }
        #expect(append)
        #expect(list.map(\.id) == ["a", "b"])
        #expect(list[0].tool?.input == .object(["command": .string("ls"), "n": .array([.number(1), .number(2.5), .null, .bool(true)])]))
        #expect(list[0].tool?.input?.pretty() == "{\n  \"command\": \"ls\",\n  \"n\": [\n    1,\n    2.5,\n    null,\n    true\n  ]\n}")

        let listing = #"{"t":"cmdResult","id":"c1","ok":true,"data":{"path":"/h/u","home":"/h/u","dirs":["a","b"],"truncated":true}}"#
        #expect(ToViewer.decode(listing) == .cmdResult(id: "c1", ok: true, error: nil, data: .listing(DirListing(path: "/h/u", home: "/h/u", dirs: ["a", "b"], truncated: true))))
        let created = #"{"t":"cmdResult","id":"c2","ok":true,"data":{"workspaceId":"w9"}}"#
        #expect(ToViewer.decode(created) == .cmdResult(id: "c2", ok: true, error: nil, data: .workspace(id: "w9")))

        let q = #"{"t":"fwd","producerId":"d:e","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"waiting","startedAt":1,"updatedAt":1,"pending":{"kind":"question","key":"k","questions":[{"question":"Which?","header":"H","multi":true,"options":[{"label":"A","description":"d"},{"label":"B"}]}]}}}}"#
        guard case .fwd(_, .session(let s))? = ToViewer.decode(q) else { Issue.record("not a session"); return }
        #expect(s.pending == .question(key: "k", questions: [Question(question: "Which?", header: "H", multi: true, options: [QuestionOption(label: "A", description: "d"), QuestionOption(label: "B")])]))
    }

    @Test func offlineRemovedAndControl() {
        #expect(ToViewer.decode(#"{"t":"offline","producerId":"p"}"#) == .offline(producerId: "p"))
        #expect(ToViewer.decode(#"{"t":"removed","producerId":"p"}"#) == .removed(producerId: "p"))
        #expect(ToViewer.decode(#"{"t":"fwd","producerId":"p","msg":{"t":"control","control":false}}"#) == .fwd(producerId: "p", msg: .control(false)))
        #expect(ToViewer.decode(#"{"t":"fwd","producerId":"p","msg":{"t":"gone","sessionId":"s"}}"#) == .fwd(producerId: "p", msg: .gone(sessionId: "s")))
    }

    @Test func decodesMutesFrame() {
        let full = #"{"t":"mutes","all":true,"workspaces":[{"producerId":"d:e","workspaceId":"w1"}],"sessions":[{"producerId":"d:e","sessionId":"s9"}]}"#
        guard case .mutes(let m)? = ToViewer.decode(full) else { Issue.record("not a mutes frame"); return }
        #expect(m.all)
        #expect(m.workspaceMuted("d:e", "w1"))
        #expect(m.sessionMuted("d:e", "s9"))
        #expect(m.muted("other:env", Session(id: "s0", paneId: "p", workspaceId: "w0")))

        let withoutAll = #"{"t":"mutes","workspaces":[{"producerId":"d:e","workspaceId":"w1"},{"bad":1}],"sessions":[]}"#
        guard case .mutes(let m2)? = ToViewer.decode(withoutAll) else { Issue.record("not a mutes frame"); return }
        #expect(!m2.all)
        #expect(m2.workspaceMuted("d:e", "w1"))
        #expect(!m2.muted("d:e", Session(id: "s1", paneId: "p", workspaceId: "w2")))
    }
}

@Suite struct EncodingTests {
    func obj(_ m: ViewerMsg) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: m.encoded()) as? [String: Any])
    }

    @Test func encodesOpenAndCommands() throws {
        #expect(ViewerMsg.open(producerId: "p", sessionId: "s").encodedString() == #"{"producerId":"p","sessionId":"s","t":"open"}"#)
        let prompt = try obj(.command(id: "c1", producerId: "p", sessionId: "s", body: .prompt(text: "hi /there")))
        #expect(prompt["t"] as? String == "cmd" && prompt["action"] as? String == "prompt" && prompt["text"] as? String == "hi /there")
        #expect(prompt["sessionId"] as? String == "s")
        let answer = try obj(.command(id: "c2", producerId: "p", sessionId: "s", body: .answer(key: "k", answers: [Answer(picks: [1, 2]), Answer(picks: [], other: "x")])))
        let answers = try #require(answer["answers"] as? [[String: Any]])
        #expect(answers.count == 2 && answers[0]["other"] == nil && answers[1]["other"] as? String == "x")
        #expect(answer["key"] as? String == "k")
    }

    @Test func windowCommandsGoWithAnEmptySessionId() throws {
        let spawn = try obj(.command(id: "c", producerId: "p", sessionId: "s", body: .spawn(workspaceId: "w", launcher: "ccc")))
        #expect(spawn["sessionId"] as? String == "" && spawn["workspaceId"] as? String == "w" && spawn["launcher"] as? String == "ccc")
        let close = try obj(.command(id: "c", producerId: "p", sessionId: "s", body: .close(paneId: "p1")))
        #expect(close["sessionId"] as? String == "" && close["paneId"] as? String == "p1")
        let create = try obj(.command(id: "c", producerId: "p", sessionId: nil, body: .wsCreate(name: nil, cwd: "~/src")))
        #expect(create["name"] == nil && create["cwd"] as? String == "~/src" && create["action"] as? String == "wsCreate")
        let list = try obj(.command(id: "c", producerId: "p", sessionId: nil, body: .listDir(path: nil)))
        #expect(list["path"] == nil && list["action"] as? String == "listDir")
        let perm = try obj(.command(id: "c", producerId: "p", sessionId: "s", body: .permission(key: "k", option: 2)))
        #expect(perm["option"] as? Int == 2)
    }

    @Test func sshFramesEncodeAndDecode() throws {
        let open = try obj(.termOpen(producerId: "p", paneId: "c-1", cols: 48, rows: 30))
        #expect(open["t"] as? String == "termOpen" && open["paneId"] as? String == "c-1" && open["cols"] as? Int == 48 && open["rows"] as? Int == 30)
        let close = try obj(.termClose(producerId: "p", paneId: "c-1"))
        #expect(close["t"] as? String == "termClose" && close["paneId"] as? String == "c-1")
        let input = try obj(.termInput(producerId: "p", paneId: "c-1", data: Data("ls\n".utf8)))
        #expect(input["t"] as? String == "termInput" && input["data"] as? String == "bHMK")
        let resize = try obj(.termResize(producerId: "p", paneId: "c-1", cols: 0, rows: 0))
        #expect(resize["t"] as? String == "termResize" && resize["cols"] as? Int == 0 && resize["rows"] as? Int == 0)
        let spawnSsh = try obj(.command(id: "s1", producerId: "p", sessionId: nil, body: .spawnSsh(workspaceId: "w1", connectionId: "conn-1")))
        #expect(spawnSsh["action"] as? String == "spawnSsh" && spawnSsh["connectionId"] as? String == "conn-1" && spawnSsh["sessionId"] as? String == "")
        let recon = try obj(.command(id: "s2", producerId: "p", sessionId: nil, body: .sshReconnect(paneId: "c-1")))
        #expect(recon["action"] as? String == "sshReconnect" && recon["paneId"] as? String == "c-1")

        let dataFrame = #"{"t":"termData","producerId":"d:e","paneId":"c-1","reset":true,"cols":80,"rows":24,"data":"aGVsbG8="}"#
        #expect(ToViewer.decode(dataFrame) == .termData(producerId: "d:e", paneId: "c-1", data: Data("hello".utf8), reset: true, cols: 80, rows: 24))
        let spawned = #"{"t":"cmdResult","id":"s1","ok":true,"data":{"paneId":"c-new"}}"#
        #expect(ToViewer.decode(spawned) == .cmdResult(id: "s1", ok: true, error: nil, data: .pane(id: "c-new")))
    }

    @Test func browserFramesEncodeAndDecode() throws {
        let open = try obj(.browserOpen(producerId: "p", paneId: "b-1", maxWidth: 960))
        #expect(open["t"] as? String == "browserOpen" && open["paneId"] as? String == "b-1" && open["maxWidth"] as? Int == 960)
        let close = try obj(.browserClose(producerId: "p", paneId: "b-1"))
        #expect(close["t"] as? String == "browserClose" && close["paneId"] as? String == "b-1")
        let click = try obj(.browserAction(producerId: "p", paneId: "b-1", action: .click(x: 0.25, y: 0.75)))
        let clickAction = try #require(click["action"] as? [String: Any])
        #expect(click["t"] as? String == "browserAction" && clickAction["kind"] as? String == "click" && clickAction["x"] as? Double == 0.25)
        let nav = try obj(.browserAction(producerId: "p", paneId: "b-1", action: .navigate(url: "https://example.com")))
        let navAction = try #require(nav["action"] as? [String: Any])
        #expect(navAction["kind"] as? String == "navigate" && navAction["url"] as? String == "https://example.com")

        let frameJson = #"{"t":"browserFrame","producerId":"d:e","paneId":"b-1","url":"https://example.com","title":"Example","loading":false,"canBack":true,"canForward":false,"viewportWidth":1200,"viewportHeight":800,"imageWidth":960,"imageHeight":640,"mime":"image/jpeg","data":"aGVsbG8="}"#
        #expect(
            ToViewer.decode(frameJson)
                == .browserFrame(
                    BrowserFrame(
                        producerId: "d:e", paneId: "b-1", url: "https://example.com", title: "Example",
                        loading: false, canBack: true, canForward: false, viewportWidth: 1200, viewportHeight: 800,
                        imageWidth: 960, imageHeight: 640, mime: "image/jpeg", data: Data("hello".utf8))))

        let treeJson = #"{"t":"fwd","producerId":"d:e","msg":{"t":"tree","workspaces":[{"id":"w1","name":"Main","panes":[],"browserPanes":[{"id":"b-1","title":"Docs","url":"http://localhost:3000","loading":true,"canBack":true}]}]}}"#
        guard case .fwd("d:e", .tree(let ws))? = ToViewer.decode(treeJson) else {
            Issue.record("expected tree with browserPanes")
            return
        }
        #expect(ws.first?.browserPanes == [BrowserPane(id: "b-1", title: "Docs", url: "http://localhost:3000", loading: true, canBack: true)])
    }
}
