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
