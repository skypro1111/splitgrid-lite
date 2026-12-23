import Foundation
import Testing

@testable import SplitGridKit

@Suite struct PushTests {
    @Test func deepLinksOpenOnlyASession() {
        let url = URL(string: "splitgrid://session?producer=dev%3Aenv%201&session=s1")!
        #expect(deepLinkSelection(url) == Selection(producerId: "dev:env 1", sessionId: "s1"))
        #expect(deepLinkSelection(URL(string: "splitgrid://session?producer=&session=")!) == nil)
        #expect(deepLinkSelection(URL(string: "splitgrid://session?producer=a")!) == nil)
        #expect(deepLinkSelection(URL(string: "splitgrid://other?producer=a&session=b")!) == nil)
        #expect(deepLinkSelection(URL(string: "https://session?producer=a&session=b")!) == nil)
    }

    @Test func pushURLsFollowTheRelay() throws {
        let prod = try relayTarget("https://stream.splitgrid.dev", devMode: false)
        #expect(prod.pushURL()?.absoluteString == "https://stream.splitgrid.dev/api/push")
        #expect(prod.pushURL(test: true)?.absoluteString == "https://stream.splitgrid.dev/api/push/test")
        let dev = try relayTarget("http://localhost:3217", devMode: true)
        #expect(dev.pushURL()?.absoluteString == "http://localhost:3217/api/push")
        #expect(prod.pushURL(device: true)?.absoluteString == "https://stream.splitgrid.dev/api/push/device")
    }

    @Test func nativeAnswersDecode() throws {
        let json = #"{"bark":null,"native":{"available":true,"devices":1},"route":"native"}"#
        let a = try JSONDecoder().decode(PushAnswer.self, from: Data(json.utf8))
        #expect(a.native == NativePushInfo(available: true, devices: 1) && a.route == .native && a.relayPushes)
        let none = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":null,"native":{"available":false,"devices":0},"route":null}"#.utf8))
        #expect(none.route == nil && !none.relayPushes)
        let future = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":null,"route":"pigeon","native":{"available":true,"devices":0}}"#.utf8))
        #expect(future.route == nil && future.native?.available == true)
        // A relay from before native pushes: Bark alone says whether it pushes.
        #expect(try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":{"keyHint":"…x","encrypted":false}}"#.utf8)).relayPushes)
        #expect(!(try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":null}"#.utf8)).relayPushes))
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

    @Test func pushAnswersDecode() throws {
        let on = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":{"keyHint":"…StUv","encrypted":true}}"#.utf8))
        #expect(on.bark == BarkInfo(keyHint: "…StUv", encrypted: true))
        let off = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"bark":null}"#.utf8))
        #expect(off.bark == nil && off.error == nil)
        let bad = try JSONDecoder().decode(PushAnswer.self, from: Data(#"{"error":"Paste the key"}"#.utf8))
        #expect(bad.error == "Paste the key")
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
        #expect(m.workspaceMuted("d:e", "w1") && !m.sessionMuted("d:e", "s1"))
        #expect(try JSONDecoder().decode(MuteSet.self, from: JSONEncoder().encode(m)) == m)
    }
}
