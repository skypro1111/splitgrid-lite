import Foundation
import Testing

@testable import SplitGridKit

@Suite struct PushTests {
    @Test func pushURLsFollowTheRelay() throws {
        let prod = try relayTarget("https://stream.splitgrid.dev", devMode: false)
        #expect(prod.pushURL()?.absoluteString == "https://stream.splitgrid.dev/api/push")
        #expect(prod.pushURL(test: true)?.absoluteString == "https://stream.splitgrid.dev/api/push/test")
        let dev = try relayTarget("http://localhost:3217", devMode: true)
        #expect(dev.pushURL()?.absoluteString == "http://localhost:3217/api/push")
        #expect(prod.pushURL(device: true)?.absoluteString == "https://stream.splitgrid.dev/api/push/device")
    }

    @Test func nativeAnswersDecode() throws {
        let json = #"{"native":{"available":true,"devices":1},"route":"native"}"#
        let a = try JSONDecoder().decode(PushAnswer.self, from: Data(json.utf8))
        #expect(a.native == NativePushInfo(available: true, devices: 1) && a.route == .native && a.relayPushes)
        let none = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"native":{"available":false,"devices":0},"route":null}"#.utf8))
        #expect(none.route == nil && !none.relayPushes)
        let future = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"route":"pigeon","native":{"available":true,"devices":0}}"#.utf8))
        #expect(future.route == nil && future.native?.available == true)
        // An older relay that still pushed through Bark: that is no route now.
        let old = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":{"keyHint":"…x","encrypted":false},"route":"bark","native":{"available":false,"devices":0}}"#.utf8))
        #expect(old.route == nil && !old.relayPushes)
    }

    @Test func deviceTokensAreLowercaseHex() {
        #expect(deviceTokenHex(Data([0x00, 0xab, 0x0f, 0xff])) == "00ab0fff")
    }

    @Test func apnsEnvironmentComesFromTheProfile() {
        let profile = { (env: String) in
            Data("0\u{82}junk<?xml version=\"1.0\"?><plist><dict><key>Entitlements</key><dict><key>aps-environment</key>\n\t<string>\(env)</string></dict></dict></plist>junk".utf8)
        }
        #expect(apnsEnvironment(provisioningProfile: profile("development")) == "sandbox")
        #expect(apnsEnvironment(provisioningProfile: profile("production")) == "production")
        #expect(apnsEnvironment(provisioningProfile: nil) == "production")
        #expect(apnsEnvironment(provisioningProfile: Data("<plist><dict></dict></plist>".utf8)) == "production")
    }

    @Test func focusIsAFrameOfItsOwn() {
        #expect(ViewerMsg.focus(active: true).encodedString() == #"{"active":true,"t":"focus"}"#)
        #expect(ViewerMsg.open(producerId: "p", sessionId: "s").encodedString() == #"{"producerId":"p","sessionId":"s","t":"open"}"#)
    }

    @Test func errorAnswersDecode() throws {
        let bad = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"error":"Pushes are not set up"}"#.utf8))
        #expect(bad.error == "Pushes are not set up" && !bad.relayPushes)
    }
}

@Suite struct MuteSetTests {
    @Test func readsTheRelaysMutesAndMatchesSessionsAndWorkspaces() throws {
        let json = #"{"route":"native","mutes":{"workspaces":[{"producerId":"d:e","workspaceId":"w1"}],"sessions":[{"producerId":"d:e","sessionId":"s9"}]}}"#
        let m = try #require(try JSONDecoder().decode(PushAnswer.self, from: Data(json.utf8)).mutes)
        #expect(m.muted("d:e", Session(id: "s1", paneId: "p", workspaceId: "w1")), "through its workspace")
        #expect(m.muted("d:e", Session(id: "s9", paneId: "p", workspaceId: "w2")))
        #expect(m.muted("d:e", Session(id: "s9/a1", paneId: "p", workspaceId: "w2", parentId: "s9")), "a subagent of a muted session")
        #expect(!m.muted("d:e", Session(id: "s1", paneId: "p", workspaceId: "w2")))
        #expect(!m.muted("x:y", Session(id: "s9", paneId: "p", workspaceId: "w1")), "another window")
        #expect(try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"route":null}"#.utf8)).mutes == nil, "an older relay")
    }

    @Test func togglesAndRoundTrips() throws {
        var m = MuteSet()
        m.setWorkspace("d:e", "w1", muted: true)
        m.setSession("d:e", "s1", muted: true)
        m.setSession("d:e", "s1", muted: false)
        m.all = true
        #expect(m.workspaceMuted("d:e", "w1") && !m.sessionMuted("d:e", "s1") && m.all)
        #expect(try JSONDecoder().decode(MuteSet.self, from: JSONEncoder().encode(m)) == m)
    }

    @Test func muteAllDecodesWithAndWithoutAllFieldAndOverridesEffectiveMute() throws {
        // Explicit `all: true` in PushAnswer (including minimal PUT /api/push/mute response).
        let onJson = #"{"ok":true,"mutes":{"all":true,"workspaces":[],"sessions":[]}}"#
        let on = try #require(try JSONDecoder().decode(PushAnswer.self, from: Data(onJson.utf8)).mutes)
        #expect(on.all)
        let s = Session(id: "s1", paneId: "p", workspaceId: "w1")
        #expect(on.muted("d:e", s), "all == true mutes every session")
        #expect(!on.workspaceMuted("d:e", "w1"), "direct workspace mute remains false")
        #expect(!on.sessionMuted("d:e", "s1"), "direct session mute remains false")

        // Explicit `all: false`.
        let offJson = #"{"ok":true,"mutes":{"all":false,"workspaces":[],"sessions":[]}}"#
        let off = try #require(try JSONDecoder().decode(PushAnswer.self, from: Data(offJson.utf8)).mutes)
        #expect(!off.all)
        #expect(!off.muted("d:e", s))

        // Omitted `all` from an older relay defaults to false.
        let legacyWire = #"{"route":"native","mutes":{"workspaces":[],"sessions":[]}}"#
        let legacy = try #require(try JSONDecoder().decode(PushAnswer.self, from: Data(legacyWire.utf8)).mutes)
        #expect(!legacy.all)
        #expect(!legacy.muted("d:e", s))

        // Omitted `all` in locally cached MuteSet JSON (UserDefaults) defaults to false.
        let legacyCache = #"{"workspaces":["d:e\nw1"],"sessions":[]}"#
        let cached = try JSONDecoder().decode(MuteSet.self, from: Data(legacyCache.utf8))
        #expect(!cached.all)
        #expect(cached.workspaceMuted("d:e", "w1"))
    }

    @Test func muteRequestEncodesAllWorkspaceAndSessionWithBooleanMuted() throws {
        let enc = JSONEncoder()
        enc.outputFormatting = [.sortedKeys]

        let allOn = try enc.encode(MuteRequest.all(muted: true))
        #expect(String(decoding: allOn, as: UTF8.self) == #"{"kind":"all","muted":true}"#)

        let allOff = try enc.encode(MuteRequest.all(muted: false))
        #expect(String(decoding: allOff, as: UTF8.self) == #"{"kind":"all","muted":false}"#)

        let ws = try enc.encode(MuteRequest.workspace(producerId: "d:e", id: "w1", muted: true))
        #expect(String(decoding: ws, as: UTF8.self) == #"{"id":"w1","kind":"workspace","muted":true,"producerId":"d:e"}"#)

        let sess = try enc.encode(MuteRequest.session(producerId: "d:e", id: "s1", muted: false))
        #expect(String(decoding: sess, as: UTF8.self) == #"{"id":"s1","kind":"session","muted":false,"producerId":"d:e"}"#)
    }
}
