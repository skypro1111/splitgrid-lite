import Foundation
import Testing

@testable import SplitGridKit

@Suite struct FilesTests {
    @Test func fileURLs() throws {
        let real = try relayTarget("https://relay.example", devMode: false)
        let u = try #require(real.fileURL(producerId: "d:e", sessionId: "s1", path: "/Users/me/My Drive/a+b&c.png"))
        #expect(u.scheme == "https" && u.host() == "relay.example" && u.path() == "/api/file")
        let q = try #require(URLComponents(url: u, resolvingAgainstBaseURL: false)?.queryItems)
        #expect(q == [.init(name: "producer", value: "d:e"), .init(name: "session", value: "s1"), .init(name: "path", value: "/Users/me/My Drive/a+b&c.png")])
        #expect(u.absoluteString.contains("a%2Bb%26c.png"))
        let dev = try relayTarget("http://localhost:3217", devMode: true)
        #expect(dev.fileURL(producerId: "p", sessionId: "s", path: "/x.png")?.absoluteString == "http://localhost:3217/api/file?producer=p&session=s&path=/x.png")
    }

    @Test func itemsCarryTheirFiles() throws {
        let json = #"{"id":"a","seq":1,"kind":"assistant","text":"x","files":[{"path":"/p/a.png","name":"a.png","size":5,"kind":"image"},{"name":"no path"}]}"#
        let it = try JSONDecoder().decode(Item.self, from: Data(json.utf8))
        #expect(it.files == [ItemFile(path: "/p/a.png", name: "a.png", size: 5, kind: "image")])
        let none = try JSONDecoder().decode(Item.self, from: Data(#"{"id":"b","seq":2,"kind":"assistant","files":"bad"}"#.utf8))
        #expect(none.files == nil)
    }

    @Test func helloSaysWhetherFilesOpen() throws {
        let frame = #"{"t":"fwd","producerId":"d:e","msg":{"t":"hello","v":1,"producerId":"d:e","deviceId":"d","envId":"e","control":true,"files":true}}"#
        guard case .fwd(_, .hello(let h)) = ToViewer.decode(Data(frame.utf8)) else { Issue.record("not a hello"); return }
        #expect(h.files)
        let s = run([.fwd(producerId: "d:e", msg: .hello(h))])
        #expect(s.producers["d:e"]?.files == true)
    }

    @Test func failuresInWords() {
        #expect(fileFailure(status: 403, error: "opening files is off in this window").contains("Settings → Remote"))
        #expect(fileFailure(status: 413, error: "too_large").contains("100 MB"))
        #expect(fileFailure(status: 500, error: nil) == "Couldn't get the file (HTTP 500).")
        #expect(localFileName("a/b.png") == "a_b.png")
        #expect(localFileName(".env") == "file.env")
    }
}
