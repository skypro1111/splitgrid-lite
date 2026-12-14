import Foundation

// Bark pushes (PROTOCOL.md, "Push"): the relay sends one when a session needs the person while the app is not in
// front, and tapping it opens the session here through the app's `splitgrid://session?producer=…&session=…` link.

/// The session a `splitgrid://` link opens; nil for anything else (a link only ever navigates).
public func deepLinkSelection(_ url: URL) -> Selection? {
    guard url.scheme?.lowercased() == "splitgrid", url.host?.lowercased() == "session",
        let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems
    else { return nil }
    let value = { (name: String) in items.first { $0.name == name }?.value ?? "" }
    let (pid, sid) = (value("producer"), value("session"))
    guard !pid.isEmpty, !sid.isEmpty, pid.count <= 512, sid.count <= 512 else { return nil }
    return Selection(producerId: pid, sessionId: sid)
}

extension RelayTarget {
    /// `/api/push` (or `/api/push/test`) on the relay, like `fileURL`.
    public func pushURL(test: Bool = false) -> URL? {
        guard var c = URLComponents(url: socketURL, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = test ? "/api/push/test" : "/api/push"
        c.query = nil
        return c.url
    }
}

/// What the relay says about the saved Bark setting (never the keys themselves).
public struct BarkInfo: Decodable, Equatable, Sendable {
    public var keyHint: String
    public var encrypted: Bool
    public init(keyHint: String, encrypted: Bool) {
        self.keyHint = keyHint
        self.encrypted = encrypted
    }
}

/// A `/api/push` answer: `{"bark": …}` on success, `{"error": "…"}` otherwise.
public struct PushAnswer: Decodable, Sendable {
    public var bark: BarkInfo?
    public var error: String?
    public var ok: Bool?
}
