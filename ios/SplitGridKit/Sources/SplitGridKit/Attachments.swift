import Foundation
import Observation
import UniformTypeIdentifiers

// Attachments (PROTOCOL.md, "Attachments"): a file the composer attaches is uploaded to the Mac at once
// (`POST /api/upload` on the relay), which answers with its path there; Send then names the paths in the prompt.

/// The largest file the relay takes for upload.
public let maxUploadBytes: Int64 = 25 * 1024 * 1024
/// The relay runs at most 3 uploads at once per user; more get 429, so the app queues the rest.
public let maxConcurrentUploads = 3
/// A paste of more text than this (JS string length, UTF-16 units) is attached as a `txt` file instead.
public let longPasteLimit = 4000

extension RelayTarget {
    /// `POST /api/upload` on the relay, on the socket's host over https (http for the dev relay).
    public func uploadURL(producerId: String, sessionId: String, ext: String) -> URL? {
        guard var c = URLComponents(url: socketURL, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = "/api/upload"
        c.queryItems = [URLQueryItem(name: "producer", value: producerId), URLQueryItem(name: "session", value: sessionId), URLQueryItem(name: "ext", value: ext)]
        c.percentEncodedQuery = c.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        return c.url
    }
}

/// An extension the relay takes: 1–10 of `[a-z0-9]`.
public func isUploadExt(_ ext: String) -> Bool {
    (1...10).contains(ext.utf8.count) && ext.utf8.allSatisfy { (0x61...0x7a).contains($0) || (0x30...0x39).contains($0) }
}

/// The `ext` for a file name: its last extension in lower case, or `bin` when it has none the relay takes.
public func uploadExt(forName name: String) -> String {
    guard let dot = name.lastIndex(of: "."), dot != name.startIndex else { return "bin" }
    let ext = name[name.index(after: dot)...].lowercased()
    return isUploadExt(ext) ? ext : "bin"
}

/// What a text paste becomes.
public enum PastedText: Equatable, Sendable {
    /// Goes into the composer's text.
    case insert(String)
    /// Over the limit: uploaded as a `txt` file.
    case attach(Data)
}

public func pastedText(_ text: String) -> PastedText {
    text.utf16.count > longPasteLimit ? .attach(Data(text.utf8)) : .insert(text)
}

/// The prompt Send sends: the text, a blank line, then one `[Attached: <path>]` line per file. With no text, only the
/// lines; with no files, only the text.
public func attachmentPrompt(text: String, paths: [String]) -> String {
    let t = jsTrim(text)
    let lines = paths.map { "[Attached: \($0)]" }.joined(separator: "\n")
    if paths.isEmpty { return t }
    return t.isEmpty ? lines : t + "\n\n" + lines
}

/// A prompt's text as its bubble shows it: the `[Attached: <path>]` lines of files listed under it are left out, as
/// their chips stand for them. A line whose file isn't listed (gone, or not a media file) stays.
public func promptDisplayText(_ text: String, files: [ItemFile]) -> String {
    let names = Set(files.map(\.name))
    guard !names.isEmpty else { return text }
    let kept = text.components(separatedBy: "\n").filter { line in
        let l = jsTrim(line)
        guard l.hasPrefix("[Attached: /"), l.hasSuffix("]") else { return true }
        let path = l.dropFirst("[Attached: ".count).dropLast()
        return !names.contains(String(path.split(separator: "/").last ?? ""))
    }
    return jsTrim(kept.joined(separator: "\n"))
}

/// The relay's answer to an upload: the file's absolute path on the Mac.
public struct UploadAnswer: Decodable, Equatable, Sendable {
    public var path: String
    public var size: Int64

    /// The answer when it names a usable path (absolute, one line), else nil.
    public static func decode(_ data: Data) -> UploadAnswer? {
        guard let a = try? JSONDecoder().decode(UploadAnswer.self, from: data), a.path.hasPrefix("/"),
            !a.path.contains(where: { $0.isNewline || $0 == "]" })
        else { return nil }
        return a
    }
}

struct ErrorAnswer: Decodable { var error: String? }

/// What went wrong uploading, in words for the chip.
public func uploadFailure(status: Int, error: String?) -> String {
    switch (status, error) {
    case (400, "bad_ext"): "The relay refused this file type."
    case (401, _): "Sign in again to attach files."
    case (403, _): "Control is off in this window."
    case (404, _): "The session is gone."
    case (409, _): "This Lite can't take attachments; update it on the Mac."
    case (413, _), (502, "too_large"): "Too large: attachments up to 25 MB."
    case (429, _): "Too many uploads at once; try again shortly."
    case (502, "quota"): "The Mac keeps too many attachments for this window (200 MB or 500 files)."
    case (502, "uploads_disabled"): "Attachments are off on the Mac."
    case (502, "control_off"): "Control is off in this window."
    case (502, "unknown_session"): "The session is gone."
    case (502, "write_failed"): "The Mac couldn't save the file."
    case (503, _): "The window is offline."
    case (504, _): "The Mac didn't answer."
    default: "Upload failed" + (error.map { " (\($0))" } ?? " (HTTP \(status))") + "."
    }
}

/// A failure worth a retry button: anything but a file that is too large.
func retryable(status: Int, error: String?) -> Bool { status != 413 && error != "too_large" }

/// The upload request (without the token): POST, the file's bytes, `Content-Length` set (the relay requires it).
public func uploadRequest(_ url: URL, size: Int64) -> URLRequest {
    var req = URLRequest(url: url)
    req.httpMethod = "POST"
    req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
    req.setValue(String(size), forHTTPHeaderField: "Content-Length")
    req.timeoutInterval = 120
    return req
}

// ── State ───────────────────────────────────────────────────────────────────

/// Which window and session an attachment goes to, and through which relay and account (`uploadOriginKey`): the
/// app signs an upload only while that is still the current one.
public struct UploadTarget: Hashable, Sendable {
    public var producerId: String
    public var sessionId: String
    public var origin: String
    public init(producerId: String, sessionId: String, origin: String = "") {
        self.producerId = producerId
        self.sessionId = sessionId
        self.origin = origin
    }
}

/// The relay and account an attachment belongs to: the socket's address and the signed-in user's id (nil: dev mode).
public func uploadOriginKey(_ target: RelayTarget, userId: String?) -> String {
    let who: String
    switch target {
    case .dev: who = "dev"
    case .authenticated: who = "user:" + (userId ?? "")
    }
    return target.socketURL.absoluteString + "\n" + who
}

public enum AttachmentKind: String, Sendable, Equatable {
    case image, text, file
}

public enum UploadState: Sendable, Equatable {
    /// Waiting for a free slot.
    case queued
    /// Sending; the fraction sent (0…1).
    case uploading(Double)
    case uploaded(path: String)
    case failed(String, retry: Bool)
}

public struct Attachment: Identifiable, Sendable, Equatable {
    public let id: String
    /// Order of attaching across all sessions: queued uploads start oldest first.
    public let seq: Int
    public var name: String
    public var kind: AttachmentKind
    public var ext: String
    public var size: Int64
    /// The copy the app keeps until the prompt is sent or the chip removed; nil when it was never copied (too large).
    public var localURL: URL?
    public var target: UploadTarget
    public var state: UploadState

    public var path: String? {
        if case .uploaded(let p) = state { p } else { nil }
    }
    public var isPending: Bool {
        switch state {
        case .queued, .uploading: true
        default: false
        }
    }
}

/// A list of a session's attachments is ready to send when every one has its path.
public func attachmentsReady(_ list: [Attachment]) -> Bool { list.allSatisfy { $0.path != nil } }

/// The queued attachments to start now, oldest first, so that no more than `limit` run at once.
public func uploadsToStart(_ lists: [String: [Attachment]], limit: Int) -> [(key: String, id: String)] {
    let all = lists.flatMap { k, l in l.map { (key: k, a: $0) } }
    let running = all.count { if case .uploading = $0.a.state { true } else { false } }
    let free = max(0, limit - running)
    return all.filter { $0.a.state == .queued }.sorted { $0.a.seq < $1.a.seq }.prefix(free).map { ($0.key, $0.a.id) }
}

/// How an upload ended.
public enum UploadOutcome: Sendable, Equatable {
    case uploaded(path: String)
    case failed(String, retry: Bool)
    case cancelled
}

/// Sends one file to the relay.
public protocol Uploader: Sendable {
    func upload(file: URL, size: Int64, ext: String, target: UploadTarget, progress: @escaping @Sendable (Double) -> Void) async -> UploadOutcome
}

/// The attachments of every session's composer, kept while the chat is closed, with their uploads.
@MainActor @Observable
public final class UploadQueue {
    public private(set) var lists: [String: [Attachment]] = [:]
    @ObservationIgnored private var tasks: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private let uploader: any Uploader
    @ObservationIgnored private var seq = 0
    @ObservationIgnored private let limit: Int
    /// The current relay and account (`uploadOriginKey`); nil while there is none. `add` takes only attachments made
    /// for it, so one prepared while the user signed out or switched is dropped.
    @ObservationIgnored public var origin: String? = ""

    public init(uploader: any Uploader, limit: Int = maxConcurrentUploads) {
        self.uploader = uploader
        self.limit = limit
    }

    public func attachments(_ key: String) -> [Attachment] { lists[key] ?? [] }

    /// Attaches a file the queue now owns (it deletes it once sent or removed); its upload starts when a slot is free.
    /// A file over 25 MB shows as failed at once. One made for another origin is deleted and not attached (nil).
    @discardableResult
    public func add(key: String, target: UploadTarget, name: String, kind: AttachmentKind, ext: String, file: URL?, size: Int64) -> String? {
        guard let origin, target.origin == origin else {
            if let file { try? FileManager.default.removeItem(at: file) }
            return nil
        }
        seq += 1
        let id = "a\(seq)"
        let tooBig = size > maxUploadBytes
        if tooBig, let file { try? FileManager.default.removeItem(at: file) }
        let state: UploadState =
            tooBig ? .failed(uploadFailure(status: 413, error: nil), retry: false) : file == nil ? .failed("Couldn't read the file.", retry: false) : .queued
        let a = Attachment(
            id: id, seq: seq, name: name, kind: kind, ext: isUploadExt(ext) ? ext : "bin", size: size, localURL: tooBig ? nil : file, target: target,
            state: state)
        lists[key, default: []].append(a)
        pump()
        return id
    }

    /// Takes a chip away: stops its upload and deletes the app's copy.
    public func remove(key: String, id: String) {
        tasks.removeValue(forKey: id)?.cancel()
        if let a = lists[key]?.first(where: { $0.id == id }), let u = a.localURL { try? FileManager.default.removeItem(at: u) }
        lists[key]?.removeAll { $0.id == id }
        if lists[key]?.isEmpty == true { lists[key] = nil }
        pump()
    }

    public func retry(key: String, id: String) {
        guard let i = lists[key]?.firstIndex(where: { $0.id == id }), case .failed(_, true) = lists[key]![i].state, lists[key]![i].localURL != nil
        else { return }
        lists[key]![i].state = .queued
        pump()
    }

    /// After the prompt went out: drops the session's attachments and their copies.
    public func clear(key: String) {
        for a in lists[key] ?? [] { remove(key: key, id: a.id) }
    }

    /// Sign-out, or another relay or account: stops every upload and drops every attachment and its copy.
    public func clearAll() {
        for t in tasks.values { t.cancel() }
        tasks = [:]
        for a in lists.values.joined() { if let u = a.localURL { try? FileManager.default.removeItem(at: u) } }
        lists = [:]
    }

    private func update(_ key: String, _ id: String, _ f: (inout Attachment) -> Void) {
        guard let i = lists[key]?.firstIndex(where: { $0.id == id }) else { return }
        f(&lists[key]![i])
    }

    private func pump() {
        for (key, id) in uploadsToStart(lists, limit: limit) {
            guard let a = lists[key]?.first(where: { $0.id == id }), let file = a.localURL else { continue }
            update(key, id) { $0.state = .uploading(0) }
            let uploader = self.uploader
            let me = WeakQueue(self)
            tasks[id] = Task { @MainActor in
                let outcome = await uploader.upload(file: file, size: a.size, ext: a.ext, target: a.target) { fraction in
                    Task { @MainActor in
                        me.queue?.update(key, id) { if case .uploading = $0.state { $0.state = .uploading(min(1, max(0, fraction))) } }
                    }
                }
                me.queue?.finish(key, id, outcome)
            }
        }
    }

    private func finish(_ key: String, _ id: String, _ outcome: UploadOutcome) {
        tasks[id] = nil
        switch outcome {
        case .uploaded(let path): update(key, id) { $0.state = .uploaded(path: path) }
        case .failed(let why, let retry): update(key, id) { $0.state = .failed(why, retry: retry) }
        case .cancelled: break
        }
        pump()
    }
}

@MainActor final class WeakQueue {
    weak var queue: UploadQueue?
    init(_ q: UploadQueue) { queue = q }
}

// ── HTTP ────────────────────────────────────────────────────────────────────

/// Uploads over URLSession. `request` builds the signed request (URL and bearer token) for a target and ext; asked
/// again with `forceRefresh` after a 401, as the other relay calls do. Nil: not connected or signed out.
public struct HTTPUploader: Uploader {
    public typealias Sign = @Sendable (_ target: UploadTarget, _ ext: String, _ size: Int64, _ forceRefresh: Bool) async -> URLRequest?
    let session: URLSession
    let request: Sign

    public init(session: URLSession = .shared, request: @escaping Sign) {
        self.session = session
        self.request = request
    }

    public func upload(file: URL, size: Int64, ext: String, target: UploadTarget, progress: @escaping @Sendable (Double) -> Void) async -> UploadOutcome {
        for attempt in 0..<2 {
            guard var req = await request(target, ext, size, attempt > 0) else { return .failed("Not connected to the relay.", retry: true) }
            req.httpMethod = "POST"
            req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
            req.setValue(String(size), forHTTPHeaderField: "Content-Length")
            let data: Data
            let status: Int
            do {
                let (d, r) = try await session.upload(for: req, fromFile: file, delegate: ProgressDelegate(progress))
                data = d
                status = (r as? HTTPURLResponse)?.statusCode ?? 0
            } catch {
                if Task.isCancelled || (error as? URLError)?.code == .cancelled { return .cancelled }
                return .failed("Couldn't reach the relay: \(error.localizedDescription)", retry: true)
            }
            if status == 401 && attempt == 0 { continue }
            guard (200..<300).contains(status) else {
                let err = (try? JSONDecoder().decode(ErrorAnswer.self, from: data))?.error
                return .failed(uploadFailure(status: status, error: err), retry: retryable(status: status, error: err))
            }
            guard let answer = UploadAnswer.decode(data) else { return .failed("The relay's answer had no path.", retry: true) }
            progress(1)
            return .uploaded(path: answer.path)
        }
        return .failed(uploadFailure(status: 401, error: nil), retry: true)
    }
}

final class ProgressDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    let progress: @Sendable (Double) -> Void
    init(_ progress: @escaping @Sendable (Double) -> Void) { self.progress = progress }

    func urlSession(_ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64) {
        guard totalBytesExpectedToSend > 0 else { return }
        progress(Double(totalBytesSent) / Double(totalBytesExpectedToSend))
    }
}

/// What the composer does with a clipboard item, and the type to read it as.
public enum PasteKind: Equatable, Sendable {
    case image(UTType), text(UTType), file(UTType)
    public var isText: Bool { if case .text = self { true } else { false } }
}

/// An item offers the same thing in several types, the best first: the first picture or text wins (a copied table
/// may also offer a picture of itself), then a link, as text; anything else is a file. Styled text alone is a file.
public func pasteKind(_ types: [UTType]) -> PasteKind? {
    for t in types {
        if t.conforms(to: .image) { return .image(t) }
        if t.conforms(to: .plainText) { return .text(t) }
    }
    if let url = types.first(where: { $0.conforms(to: .url) && !$0.conforms(to: .fileURL) }) { return .text(url) }
    return types.first { $0.conforms(to: .data) && !$0.conforms(to: .url) }.map(PasteKind.file)
}

/// Pasted text's characters: UTF-16 types as such, the rest as UTF-8.
public func pastedString(_ data: Data, _ type: UTType) -> String? {
    if type.conforms(to: .utf16PlainText) || type.conforms(to: .utf16ExternalPlainText) { return String(data: data, encoding: .utf16) }
    return String(data: data, encoding: .utf8)
}

/// A pasted file's name, with its type's extension when it has none; never a path.
public func pastedFileName(_ suggested: String?, _ type: UTType) -> String {
    let name = (suggested ?? "").split(separator: "/").last.map(String.init) ?? ""
    let base = name.isEmpty || name == "." || name == ".." ? "Pasted file" : name
    if !(base as NSString).pathExtension.isEmpty { return base }
    return type.preferredFilenameExtension.map { "\(base).\($0)" } ?? base
}
