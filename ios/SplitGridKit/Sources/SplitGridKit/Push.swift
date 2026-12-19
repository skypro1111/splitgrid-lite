import Foundation

// Pushes (PROTOCOL.md, "Push"): the relay sends one when a session needs the person while the app is not in front,
// natively (APNs, to the token this app registers) or through Bark. Tapping a native push opens the session from
// its `producerId`/`sessionId`; a Bark push opens the app's `splitgrid://session?producer=…&session=…` link.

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
    /// `/api/push` (or `/api/push/test`, `/api/push/device`) on the relay, like `fileURL`.
    public func pushURL(test: Bool = false, device: Bool = false) -> URL? {
        guard var c = URLComponents(url: socketURL, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = test ? "/api/push/test" : device ? "/api/push/device" : "/api/push"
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

/// What the relay says about native pushes: whether it has an APNs key, and how many phones of the user it knows.
public struct NativePushInfo: Decodable, Equatable, Sendable {
    public var available: Bool
    public var devices: Int
    public init(available: Bool, devices: Int) {
        self.available = available
        self.devices = devices
    }
}

/// How the relay would push an alert now.
public enum PushRoute: String, Decodable, Sendable {
    case native, bark
}

/// A `/api/push` answer: `{"bark": …, "native": …, "route": …}` on success, `{"error": "…"}` otherwise. A relay from
/// before native pushes sends only `bark`.
public struct PushAnswer: Decodable, Sendable {
    public var bark: BarkInfo?
    public var native: NativePushInfo?
    public var route: PushRoute?
    public var error: String?
    public var ok: Bool?

    private enum CodingKeys: String, CodingKey { case bark, native, route, error, ok }
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        bark = try c.decodeIfPresent(BarkInfo.self, forKey: .bark)
        native = try c.decodeIfPresent(NativePushInfo.self, forKey: .native)
        // An unknown route from a newer relay reads as none rather than failing the whole answer.
        route = (try? c.decodeIfPresent(String.self, forKey: .route)).flatMap { $0.flatMap(PushRoute.init(rawValue:)) }
        error = try c.decodeIfPresent(String.self, forKey: .error)
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok)
    }

    /// Whether the relay pushes this user's alerts some way (the app then leaves background notifications to it).
    /// From an older relay: whether Bark is set.
    public var relayPushes: Bool { route != nil || (native == nil && bark != nil) }
}

/// The APNs device token as the relay takes it: lowercase hex.
public func deviceTokenHex(_ token: Data) -> String {
    token.map { String(format: "%02x", $0) }.joined()
}

/// Which APNs environment the app's tokens belong to, from its embedded provisioning profile: `development` signing
/// gives sandbox tokens (also for a Release build), and no profile (App Store, TestFlight) means production.
public func apnsEnvironment(provisioningProfile: Data?) -> String {
    guard let data = provisioningProfile else { return "production" }
    // The profile is a signed plist; its XML is readable as is between the signature's bytes.
    let text = String(decoding: data, as: UTF8.self)
    guard let key = text.range(of: "<key>aps-environment</key>"),
        let open = text.range(of: "<string>", range: key.upperBound..<text.endIndex),
        let close = text.range(of: "</string>", range: open.upperBound..<text.endIndex)
    else { return "production" }
    return text[open.upperBound..<close.lowerBound].trimmingCharacters(in: .whitespaces) == "development" ? "sandbox" : "production"
}
