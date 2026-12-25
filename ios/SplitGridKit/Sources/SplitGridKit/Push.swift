import Foundation

// Pushes (PROTOCOL.md, "Push"): the relay sends one natively (APNs, to the token this app registers) when a session
// needs the person while the app is not in front. Tapping one opens the session from its `producerId`/`sessionId`.

extension RelayTarget {
    /// `/api/push` (or `/api/push/test`, `/api/push/device`, `/api/push/mute`) on the relay, like `fileURL`.
    public func pushURL(test: Bool = false, device: Bool = false, mute: Bool = false) -> URL? {
        guard var c = URLComponents(url: socketURL, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = test ? "/api/push/test" : device ? "/api/push/device" : mute ? "/api/push/mute" : "/api/push"
        c.query = nil
        return c.url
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

/// What the person muted: no push and no notification for these sessions, or for any session of these workspaces;
/// they still show and count as waiting as usual. Kept by the relay (`/api/push/mute`), so every phone agrees.
public struct MuteSet: Codable, Equatable, Sendable {
    public private(set) var workspaces: Set<String> = []
    public private(set) var sessions: Set<String> = []

    public init() {}

    private static func key(_ producerId: String, _ id: String) -> String { "\(producerId)\n\(id)" }

    public func workspaceMuted(_ producerId: String, _ workspaceId: String) -> Bool { workspaces.contains(Self.key(producerId, workspaceId)) }
    public func sessionMuted(_ producerId: String, _ sessionId: String) -> Bool { sessions.contains(Self.key(producerId, sessionId)) }

    /// Muted itself or through its workspace.
    public func muted(_ producerId: String, _ s: Session) -> Bool {
        sessionMuted(producerId, s.id) || workspaceMuted(producerId, s.workspaceId) || s.parentId.map { sessionMuted(producerId, $0) } == true
    }

    public mutating func setWorkspace(_ producerId: String, _ workspaceId: String, muted: Bool) {
        if muted { workspaces.insert(Self.key(producerId, workspaceId)) } else { workspaces.remove(Self.key(producerId, workspaceId)) }
    }

    public mutating func setSession(_ producerId: String, _ sessionId: String, muted: Bool) {
        if muted { sessions.insert(Self.key(producerId, sessionId)) } else { sessions.remove(Self.key(producerId, sessionId)) }
    }

    /// The relay's `mutes`: `{workspaces: [{producerId, workspaceId}], sessions: [{producerId, sessionId}]}`.
    struct Wire: Decodable {
        struct W: Decodable { var producerId: String; var workspaceId: String }
        struct S: Decodable { var producerId: String; var sessionId: String }
        var workspaces: [W]?
        var sessions: [S]?
    }

    init(wire: Wire) {
        for w in wire.workspaces ?? [] { workspaces.insert(Self.key(w.producerId, w.workspaceId)) }
        for s in wire.sessions ?? [] { sessions.insert(Self.key(s.producerId, s.sessionId)) }
    }
}

/// How the relay would push an alert now.
public enum PushRoute: String, Decodable, Sendable {
    case native
}

/// A `/api/push` answer: `{"native": …, "route": …, "mutes": …}` on success, `{"error": "…"}` otherwise. An older
/// relay's `bark` (and its `route: "bark"`) reads as no route.
public struct PushAnswer: Decodable, Sendable {
    public var native: NativePushInfo?
    public var route: PushRoute?
    public var error: String?
    public var ok: Bool?
    /// Nil from a relay from before mutes.
    public var mutes: MuteSet?

    private enum CodingKeys: String, CodingKey { case native, route, error, ok, mutes }
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        native = try c.decodeIfPresent(NativePushInfo.self, forKey: .native)
        // An unknown route from a newer relay reads as none rather than failing the whole answer.
        route = (try? c.decodeIfPresent(String.self, forKey: .route)).flatMap { $0.flatMap(PushRoute.init(rawValue:)) }
        error = try c.decodeIfPresent(String.self, forKey: .error)
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok)
        mutes = (try? c.decodeIfPresent(MuteSet.Wire.self, forKey: .mutes)).flatMap { $0 }.map(MuteSet.init(wire:))
    }

    /// Whether the relay pushes this user's alerts (the app then leaves background notifications to it).
    public var relayPushes: Bool { route != nil }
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
