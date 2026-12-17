import CoreGraphics
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

@testable import SplitGridKit

@Suite struct AttachmentsTests {
    @Test func uploadURLs() throws {
        let real = try relayTarget("https://relay.example", devMode: false)
        let u = try #require(real.uploadURL(producerId: "d:e", sessionId: "s+1", ext: "jpg"))
        #expect(u.scheme == "https" && u.host() == "relay.example" && u.path() == "/api/upload")
        let q = try #require(URLComponents(url: u, resolvingAgainstBaseURL: false)?.queryItems)
        #expect(q == [.init(name: "producer", value: "d:e"), .init(name: "session", value: "s+1"), .init(name: "ext", value: "jpg")])
        #expect(u.absoluteString.contains("s%2B1"))
        let dev = try relayTarget("http://localhost:3217", devMode: true)
        #expect(dev.uploadURL(producerId: "p", sessionId: "s", ext: "txt")?.absoluteString == "http://localhost:3217/api/upload?producer=p&session=s&ext=txt")
    }

    @Test func extensions() {
        #expect(uploadExt(forName: "Report.PDF") == "pdf")
        #expect(uploadExt(forName: "archive.tar.gz") == "gz")
        #expect(uploadExt(forName: "Makefile") == "bin")
        #expect(uploadExt(forName: ".env") == "bin")
        #expect(uploadExt(forName: "a.") == "bin")
        #expect(uploadExt(forName: "a.toolongextension") == "bin")
        #expect(uploadExt(forName: "a.ü") == "bin")
        #expect(uploadExt(forName: "a.mp_4") == "bin")
        #expect(uploadExt(forName: "a.1234567890") == "1234567890")
        #expect(isUploadExt("heic") && !isUploadExt("") && !isUploadExt("JPG") && !isUploadExt("٣"))
    }

    @Test func promptText() {
        #expect(attachmentPrompt(text: "  look at this \n", paths: ["/u/a.jpg", "/u/b.txt"]) == "look at this\n\n[Attached: /u/a.jpg]\n[Attached: /u/b.txt]")
        #expect(attachmentPrompt(text: " ", paths: ["/u/a.jpg"]) == "[Attached: /u/a.jpg]")
        #expect(attachmentPrompt(text: "hi", paths: []) == "hi")
    }

    @Test func longPastesBecomeFiles() {
        #expect(pastedText("short") == .insert("short"))
        let exact = String(repeating: "a", count: longPasteLimit)
        #expect(pastedText(exact) == .insert(exact))
        let long = exact + "b"
        #expect(pastedText(long) == .attach(Data(long.utf8)))
        // Counted as JS does (UTF-16 units): 2001 emoji are 4002 units.
        let emoji = String(repeating: "😀", count: 2001)
        #expect(pastedText(emoji) == .attach(Data(emoji.utf8)))
    }

    @Test func pasteTakesTheFirstPictureOrTextThenALinkThenAFile() {
        #expect(pasteKind([.png, .url]) == .image(.png))
        #expect(pasteKind([.html, .utf8PlainText, .png]) == .text(.utf8PlainText))
        #expect(pasteKind([.url]) == .text(.url))
        #expect(pasteKind([.fileURL, .pdf]) == .file(.pdf))
        #expect(pasteKind([.fileURL]) == nil)
        #expect(pasteKind([]) == nil)
    }

    @Test func pastedStringsAndNames() {
        #expect(pastedString(Data("привіт".utf8), .utf8PlainText) == "привіт")
        #expect(pastedString("привіт".data(using: .utf16)!, .utf16PlainText) == "привіт")
        #expect(pastedFileName("report", .pdf) == "report.pdf")
        #expect(pastedFileName("a/b/report.pdf", .pdf) == "report.pdf")
        #expect(pastedFileName("..", .pdf) == "Pasted file.pdf")
        #expect(pastedFileName(nil, .pdf) == "Pasted file.pdf")
    }

    @Test func answers() {
        #expect(UploadAnswer.decode(Data(#"{"path":"/Users/me/x/1-a.jpg","size":3}"#.utf8)) == UploadAnswer(path: "/Users/me/x/1-a.jpg", size: 3))
        #expect(UploadAnswer.decode(Data(#"{"path":"relative.jpg","size":3}"#.utf8)) == nil)
        #expect(UploadAnswer.decode(Data(#"{"path":"/a\nb","size":3}"#.utf8)) == nil)
        #expect(UploadAnswer.decode(Data(#"{"error":"x"}"#.utf8)) == nil)
    }

    @Test func failuresInWords() {
        #expect(uploadFailure(status: 409, error: "uploads_unsupported").contains("update it"))
        #expect(uploadFailure(status: 413, error: "too_large").contains("25 MB"))
        #expect(uploadFailure(status: 502, error: "quota").contains("200 MB"))
        #expect(uploadFailure(status: 502, error: "weird") == "Upload failed (weird).")
        #expect(uploadFailure(status: 500, error: nil) == "Upload failed (HTTP 500).")
        #expect(!retryable(status: 413, error: nil) && !retryable(status: 502, error: "too_large") && retryable(status: 429, error: nil))
    }

    @Test func requestShape() throws {
        let r = uploadRequest(URL(string: "https://r/api/upload")!, size: 42)
        #expect(r.httpMethod == "POST")
        #expect(r.value(forHTTPHeaderField: "Content-Length") == "42")
        #expect(r.value(forHTTPHeaderField: "Content-Type") == "application/octet-stream")
    }

    @Test func helloAndSnapshotSayUploads() throws {
        let frame = #"{"t":"fwd","producerId":"d:e","msg":{"t":"hello","v":1,"producerId":"d:e","deviceId":"d","envId":"e","control":true,"uploads":true}}"#
        guard case .fwd(_, .hello(let h)) = ToViewer.decode(Data(frame.utf8)) else { Issue.record("not a hello"); return }
        #expect(h.uploads)
        #expect(run([.fwd(producerId: "d:e", msg: .hello(h))]).producers["d:e"]?.uploads == true)
        let old = #"{"t":"fwd","producerId":"d:e","msg":{"t":"hello","v":1,"producerId":"d:e","deviceId":"d","envId":"e","control":true,"uploads":"yes"}}"#
        guard case .fwd(_, .hello(let h2)) = ToViewer.decode(Data(old.utf8)) else { Issue.record("not a hello"); return }
        #expect(!h2.uploads)
        let snap = #"{"t":"snapshot","producers":[{"producerId":"a","online":true,"control":true,"uploads":true},{"producerId":"b","online":true,"control":true}]}"#
        guard case .snapshot(let ps) = ToViewer.decode(Data(snap.utf8)) else { Issue.record("not a snapshot"); return }
        #expect(ps.map(\.uploads) == [true, false])
    }

    @Test func startOrderAndLimit() {
        let t = UploadTarget(producerId: "p", sessionId: "s")
        func a(_ id: String, _ seq: Int, _ st: UploadState) -> SplitGridKit.Attachment {
            SplitGridKit.Attachment(id: id, seq: seq, name: id, kind: .file, ext: "bin", size: 1, localURL: nil, target: t, state: st)
        }
        let lists = ["x": [a("1", 1, .uploading(0.5)), a("3", 3, .queued), a("5", 5, .queued)], "y": [a("2", 2, .queued), a("4", 4, .uploaded(path: "/p"))]]
        #expect(uploadsToStart(lists, limit: 3).map(\.id) == ["2", "3"])
        #expect(uploadsToStart(lists, limit: 1).isEmpty)
        #expect(attachmentsReady([a("4", 4, .uploaded(path: "/p"))]) && !attachmentsReady([a("4", 4, .failed("x", retry: true))]) && attachmentsReady([]))
    }
}

// ── The queue, with an uploader the test drives ─────────────────────────────

actor FakeUploader: Uploader {
    var started: [String] = []
    private var waiting: [String: CheckedContinuation<UploadOutcome, Never>] = [:]

    nonisolated func upload(file: URL, size: Int64, ext: String, target: UploadTarget, progress: @escaping @Sendable (Double) -> Void) async -> UploadOutcome {
        await withTaskCancellationHandler {
            await withCheckedContinuation { c in Task { await self.begin(file.lastPathComponent, c) } }
        } onCancel: {
            Task { await self.finish(file.lastPathComponent, .cancelled) }
        }
    }

    private func begin(_ name: String, _ c: CheckedContinuation<UploadOutcome, Never>) {
        started.append(name)
        waiting[name] = c
    }

    func finish(_ name: String, _ outcome: UploadOutcome) {
        waiting.removeValue(forKey: name)?.resume(returning: outcome)
    }
}

@MainActor
func settle(_ until: @MainActor () async -> Bool) async {
    for _ in 0..<200 {
        if await until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

@Suite @MainActor struct UploadQueueTests {
    func tempFile(_ name: String, _ bytes: Int = 3) throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "sg-attach-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appending(path: name)
        try Data(count: bytes).write(to: u)
        return u
    }

    @Test func uploadsThreeAtATimeAndKeepsPaths() async throws {
        let up = FakeUploader()
        let q = UploadQueue(uploader: up)
        let t = UploadTarget(producerId: "p", sessionId: "s")
        var files: [URL] = []
        for i in 1...4 {
            let f = try tempFile("f\(i).txt")
            files.append(f)
            q.add(key: "k", target: t, name: "f\(i).txt", kind: .file, ext: "txt", file: f, size: 3)
        }
        await settle { await up.started.count == 3 }
        #expect(Set(await up.started) == ["f1.txt", "f2.txt", "f3.txt"])
        #expect(q.attachments("k").map(\.state) == [.uploading(0), .uploading(0), .uploading(0), .queued])
        #expect(!attachmentsReady(q.attachments("k")))

        await up.finish("f2.txt", .uploaded(path: "/m/2.txt"))
        await settle { await up.started.count == 4 }
        #expect(q.attachments("k")[1].path == "/m/2.txt")

        await up.finish("f1.txt", .failed("nope", retry: true))
        await settle { q.attachments("k")[0].state == .failed("nope", retry: true) }
        q.retry(key: "k", id: q.attachments("k")[0].id)
        await settle { await up.started.count == 5 }
        #expect(await up.started.last == "f1.txt")

        // Removing a chip stops its upload and deletes the copy.
        let third = q.attachments("k")[2]
        q.remove(key: "k", id: third.id)
        #expect(!FileManager.default.fileExists(atPath: files[2].path))
        #expect(q.attachments("k").count == 3)

        for n in ["f1.txt", "f4.txt"] { await up.finish(n, .uploaded(path: "/m/\(n)")) }
        await settle { attachmentsReady(q.attachments("k")) }
        #expect(q.attachments("k").compactMap(\.path) == ["/m/f1.txt", "/m/2.txt", "/m/f4.txt"])

        q.clear(key: "k")
        #expect(q.attachments("k").isEmpty && q.lists.isEmpty)
        #expect(files.allSatisfy { !FileManager.default.fileExists(atPath: $0.path) })
    }

    @Test func clearAllStopsUploadsAndDeletesCopies() async throws {
        let up = FakeUploader()
        let q = UploadQueue(uploader: up)
        let f1 = try tempFile("one.txt"), f2 = try tempFile("two.txt")
        q.add(key: "a", target: UploadTarget(producerId: "p", sessionId: "s1", origin: "o"), name: "one.txt", kind: .file, ext: "txt", file: f1, size: 3)
        q.add(key: "b", target: UploadTarget(producerId: "p", sessionId: "s2", origin: "o"), name: "two.txt", kind: .file, ext: "txt", file: f2, size: 3)
        await settle { await up.started.count == 2 }
        q.clearAll()
        #expect(q.lists.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: f1.path) && !FileManager.default.fileExists(atPath: f2.path))
        // A late answer for a dropped upload changes nothing.
        await up.finish("one.txt", .uploaded(path: "/m/1"))
        try? await Task.sleep(for: .milliseconds(20))
        #expect(q.lists.isEmpty)
    }

    @Test func refusesAttachmentsMadeForAnotherOrigin() async throws {
        let up = FakeUploader()
        let q = UploadQueue(uploader: up)
        q.origin = "relay-a\nuser:1"
        let f = try tempFile("late.jpg")
        // Picked while signed in as user 1; the user switched before the photo was ready.
        let picked = UploadTarget(producerId: "p", sessionId: "s", origin: "relay-a\nuser:1")
        q.clearAll()
        q.origin = "relay-a\nuser:2"
        #expect(q.add(key: "k", target: picked, name: "late.jpg", kind: .image, ext: "jpg", file: f, size: 3) == nil)
        #expect(q.lists.isEmpty && !FileManager.default.fileExists(atPath: f.path))
        q.origin = nil
        let g = try tempFile("none.jpg")
        #expect(q.add(key: "k", target: UploadTarget(producerId: "p", sessionId: "s", origin: ""), name: "none.jpg", kind: .image, ext: "jpg", file: g, size: 3) == nil)
        #expect(!FileManager.default.fileExists(atPath: g.path))
        q.origin = "relay-a\nuser:2"
        let h = try tempFile("ok.jpg")
        #expect(q.add(key: "k", target: UploadTarget(producerId: "p", sessionId: "s", origin: "relay-a\nuser:2"), name: "ok.jpg", kind: .image, ext: "jpg", file: h, size: 3) != nil)
        await settle { await up.started == ["ok.jpg"] }
        #expect(await up.started == ["ok.jpg"])
    }

    @Test func originsTellRelaysAndAccountsApart() throws {
        let real = try relayTarget("https://relay.example", devMode: false)
        let other = try relayTarget("https://other.example", devMode: false)
        let dev = try relayTarget("http://localhost:3217", devMode: true)
        let keys = [uploadOriginKey(real, userId: "u1"), uploadOriginKey(real, userId: "u2"), uploadOriginKey(other, userId: "u1"), uploadOriginKey(dev, userId: nil)]
        #expect(Set(keys).count == 4)
        #expect(uploadOriginKey(real, userId: "u1") == uploadOriginKey(real, userId: "u1"))
    }

    @Test func tooLargeFailsAtOnce() async throws {
        let up = FakeUploader()
        let q = UploadQueue(uploader: up)
        let f = try tempFile("big.bin")
        q.add(key: "k", target: UploadTarget(producerId: "p", sessionId: "s"), name: "big.bin", kind: .file, ext: "bin", file: f, size: maxUploadBytes + 1)
        let a = try #require(q.attachments("k").first)
        #expect(a.state == .failed(uploadFailure(status: 413, error: nil), retry: false) && a.localURL == nil)
        #expect(!FileManager.default.fileExists(atPath: f.path))
        q.retry(key: "k", id: a.id)
        #expect(q.attachments("k").first?.state == a.state)
        try? await Task.sleep(for: .milliseconds(20))
        #expect(await up.started.isEmpty)
    }
}

// ── HTTP, against a stubbed URLSession ──────────────────────────────────────

final class StubProtocol: URLProtocol, @unchecked Sendable {
    struct Reply: Sendable {
        var status: Int
        var body: String
    }
    nonisolated(unsafe) static var replies: [Reply] = []
    nonisolated(unsafe) static var seen: [URLRequest] = []
    static let lock = NSLock()

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        let reply: Reply = Self.lock.withLock {
            Self.seen.append(request)
            return Self.replies.isEmpty ? Reply(status: 500, body: "") : Self.replies.removeFirst()
        }
        let r = HTTPURLResponse(url: request.url!, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: r, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(reply.body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

@Suite(.serialized) struct HTTPUploaderTests {
    func uploader(_ replies: [StubProtocol.Reply]) -> HTTPUploader {
        StubProtocol.lock.withLock {
            StubProtocol.replies = replies
            StubProtocol.seen = []
        }
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubProtocol.self]
        let session = URLSession(configuration: config)
        return HTTPUploader(session: session) { target, ext, size, force in
            let url = RelayTarget.dev(URL(string: "ws://localhost:3217/ws/viewer")!).uploadURL(producerId: target.producerId, sessionId: target.sessionId, ext: ext)!
            var r = uploadRequest(url, size: size)
            r.setValue("Bearer \(force ? "fresh" : "stale")", forHTTPHeaderField: "Authorization")
            return r
        }
    }

    func file() throws -> URL {
        let u = FileManager.default.temporaryDirectory.appending(path: "sg-upload-\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: u)
        return u
    }

    @Test func uploadsAndRefreshesAfter401() async throws {
        let up = uploader([.init(status: 401, body: #"{"error":"unauthorized"}"#), .init(status: 200, body: #"{"path":"/Users/me/up/1.txt","size":5}"#)])
        let f = try file()
        defer { try? FileManager.default.removeItem(at: f) }
        let out = await up.upload(file: f, size: 5, ext: "txt", target: UploadTarget(producerId: "d:e", sessionId: "s1")) { _ in }
        #expect(out == .uploaded(path: "/Users/me/up/1.txt"))
        let seen = StubProtocol.lock.withLock { StubProtocol.seen }
        #expect(seen.count == 2)
        #expect(seen.map { $0.value(forHTTPHeaderField: "Authorization") } == ["Bearer stale", "Bearer fresh"])
        #expect(seen[1].httpMethod == "POST" && seen[1].url?.absoluteString == "http://localhost:3217/api/upload?producer=d:e&session=s1&ext=txt")
        #expect(seen[1].value(forHTTPHeaderField: "Content-Type") == "application/octet-stream")
    }

    @Test func errorsInWords() async throws {
        let f = try file()
        defer { try? FileManager.default.removeItem(at: f) }
        let t = UploadTarget(producerId: "p", sessionId: "s")
        #expect(await uploader([.init(status: 409, body: #"{"error":"uploads_unsupported"}"#)]).upload(file: f, size: 5, ext: "txt", target: t) { _ in }
            == .failed(uploadFailure(status: 409, error: "uploads_unsupported"), retry: true))
        #expect(await uploader([.init(status: 413, body: #"{"error":"too_large"}"#)]).upload(file: f, size: 5, ext: "txt", target: t) { _ in }
            == .failed(uploadFailure(status: 413, error: "too_large"), retry: false))
        #expect(await uploader([.init(status: 200, body: #"{"size":5}"#)]).upload(file: f, size: 5, ext: "txt", target: t) { _ in }
            == .failed("The relay's answer had no path.", retry: true))
        let signedOut = HTTPUploader(session: .shared) { _, _, _, _ in nil }
        #expect(await signedOut.upload(file: f, size: 5, ext: "txt", target: t) { _ in } == .failed("Not connected to the relay.", retry: true))
    }
}

// ── Images ──────────────────────────────────────────────────────────────────

func encodedImage(width: Int, height: Int, type: UTType, orientation: Int? = nil, extra: [CFString: Any] = [:]) throws -> Data {
    let ctx = try #require(
        CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
    ctx.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
    ctx.fill(CGRect(x: 0, y: 0, width: width / 2, height: height))
    let img = try #require(ctx.makeImage())
    let out = NSMutableData()
    let dst = try #require(CGImageDestinationCreateWithData(out, type.identifier as CFString, 1, nil))
    var props = extra
    if let orientation { props[kCGImagePropertyOrientation] = orientation }
    CGImageDestinationAddImage(dst, img, props as CFDictionary)
    #expect(CGImageDestinationFinalize(dst))
    return out as Data
}

@Suite struct AttachImagesTests {
    @Test func smallPNGIsEncodedAgain() throws {
        let png = try encodedImage(width: 300, height: 200, type: .png)
        let p = try #require(prepareImage(png))
        #expect(p.ext == "png" && p.data != png && p.width == 300 && p.height == 200)
    }

    /// Location, camera and text metadata of the source never reach the output.
    @Test func metadataIsDropped() throws {
        let gps: [CFString: Any] = [kCGImagePropertyGPSLatitude: 50.45, kCGImagePropertyGPSLatitudeRef: "N", kCGImagePropertyGPSLongitude: 30.52,
            kCGImagePropertyGPSLongitudeRef: "E"]
        let exif: [CFString: Any] = [kCGImagePropertyExifUserComment: "secret comment", kCGImagePropertyExifDateTimeOriginal: "2026:01:02 03:04:05"]
        let pngText: [CFString: Any] = [kCGImagePropertyPNGDescription: "secret description", kCGImagePropertyPNGAuthor: "someone"]
        let tiff: [CFString: Any] = [kCGImagePropertyTIFFMake: "Phone", kCGImagePropertyTIFFModel: "X"]
        let extra: [CFString: Any] = [kCGImagePropertyGPSDictionary: gps, kCGImagePropertyExifDictionary: exif, kCGImagePropertyTIFFDictionary: tiff,
            kCGImagePropertyPNGDictionary: pngText]
        for type in [UTType.png, .jpeg] {
            let src = try encodedImage(width: 300, height: 200, type: type, extra: extra)
            // The fixture really carries GPS, else the check below proves nothing.
            let inSrc = try #require(CGImageSourceCreateWithData(src as CFData, nil))
            let inProps = try #require(CGImageSourceCopyPropertiesAtIndex(inSrc, 0, nil) as? [CFString: Any])
            #expect(inProps[kCGImagePropertyGPSDictionary] != nil, "fixture \(type) has no GPS")
            let p = try #require(prepareImage(src))
            let out = try #require(CGImageSourceCreateWithData(p.data as CFData, nil))
            let props = try #require(CGImageSourceCopyPropertiesAtIndex(out, 0, nil) as? [CFString: Any])
            #expect(props[kCGImagePropertyGPSDictionary] == nil)
            #expect(props[kCGImagePropertyTIFFDictionary] == nil)
            let exifOut = props[kCGImagePropertyExifDictionary] as? [CFString: Any] ?? [:]
            #expect(exifOut[kCGImagePropertyExifUserComment] == nil && exifOut[kCGImagePropertyExifDateTimeOriginal] == nil)
            let pngOut = props[kCGImagePropertyPNGDictionary] as? [CFString: Any] ?? [:]
            #expect(pngOut[kCGImagePropertyPNGDescription] == nil && pngOut[kCGImagePropertyPNGAuthor] == nil)
            for needle in ["secret", "Phone", "someone", "2026:01:02"] {
                #expect(p.data.range(of: Data(needle.utf8)) == nil, "\(needle) left in \(type)")
            }
        }
    }

    @Test func largePNGIsScaledDownAndStaysPNG() throws {
        let png = try encodedImage(width: 4096, height: 1024, type: .png)
        let p = try #require(prepareImage(png))
        #expect(p.ext == "png" && p.width == 2048 && p.height == 512)
    }

    @Test func otherFormatsBecomeJPEG() throws {
        // TIFF stands in for HEIC, which not every Mac that runs the tests can encode.
        let tiff = try encodedImage(width: 3000, height: 4000, type: .tiff)
        let p = try #require(prepareImage(tiff))
        #expect(p.ext == "jpg" && p.width == 1536 && p.height == 2048)
        let src = try #require(CGImageSourceCreateWithData(p.data as CFData, nil))
        #expect(CGImageSourceGetType(src) as String? == UTType.jpeg.identifier)
        let small = try #require(prepareImage(try encodedImage(width: 100, height: 50, type: .jpeg)))
        #expect(small.ext == "jpg" && small.width == 100 && small.height == 50)
    }

    @Test func turnedPhotosAreDrawnUpright() throws {
        // Orientation 6: stored landscape, shown portrait.
        let jpg = try encodedImage(width: 400, height: 300, type: .jpeg, orientation: 6)
        let p = try #require(prepareImage(jpg))
        #expect(p.width == 300 && p.height == 400)
    }

    @Test func listedAttachmentsLeaveTheBubble() {
        let up = "/Users/me/Library/Application Support/SplitGrid/remote-uploads/s1/20261217-145631-vedcb9.jpg"
        let chip = ItemFile(path: up, name: "20261217-145631-vedcb9.jpg", size: 1, kind: "image")
        let text = attachmentPrompt(text: "What is this?", paths: [up, "/tmp/gone.png"])
        #expect(promptDisplayText(text, files: [chip]) == "What is this?\n\n[Attached: /tmp/gone.png]")
        #expect(promptDisplayText(attachmentPrompt(text: "", paths: [up]), files: [chip]) == "")
        #expect(promptDisplayText(text, files: []) == text, "no chips: the text as sent")
        #expect(promptDisplayText("see [Attached: \(up)] here", files: [chip]) == "see [Attached: \(up)] here", "only whole lines")
    }

    @Test func notAnImage() {
        #expect(prepareImage(Data("hello".utf8)) == nil)
    }
}
