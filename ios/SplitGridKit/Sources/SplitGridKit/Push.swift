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

/// What the person muted: no push and no notification for these sessions, for any session of these workspaces,
/// or for everything (`all`); they still show and count as waiting as usual. Kept by the relay (`/api/push/mute`),
/// so SplitGrid Lite and every phone agree.
public struct MuteSet: Codable, Equatable, Sendable {
    public var all: Bool = false
    public private(set) var workspaces: Set<String> = []
    public private(set) var sessions: Set<String> = []

    public init(all: Bool = false) {
        self.all = all
    }

    private enum CodingKeys: String, CodingKey { case all, workspaces, sessions }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        all = c.lenient(Bool.self, .all) ?? false
        workspaces = (try? c.decodeIfPresent(Set<String>.self, forKey: .workspaces)) ?? []
        sessions = (try? c.decodeIfPresent(Set<String>.self, forKey: .sessions)) ?? []
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(all, forKey: .all)
        try c.encode(workspaces, forKey: .workspaces)
        try c.encode(sessions, forKey: .sessions)
    }

    private static func key(_ producerId: String, _ id: String) -> String { "\(producerId)\n\(id)" }

    public func workspaceMuted(_ producerId: String, _ workspaceId: String) -> Bool { workspaces.contains(Self.key(producerId, workspaceId)) }
    public func sessionMuted(_ producerId: String, _ sessionId: String) -> Bool { sessions.contains(Self.key(producerId, sessionId)) }

    /// Muted globally (`all`), itself, through its workspace, or through its parent session.
    public func muted(_ producerId: String, _ s: Session) -> Bool {
        all || sessionMuted(producerId, s.id) || workspaceMuted(producerId, s.workspaceId) || s.parentId.map { sessionMuted(producerId, $0) } == true
    }

    public mutating func setWorkspace(_ producerId: String, _ workspaceId: String, muted: Bool) {
        if muted { workspaces.insert(Self.key(producerId, workspaceId)) } else { workspaces.remove(Self.key(producerId, workspaceId)) }
    }

    public mutating func setSession(_ producerId: String, _ sessionId: String, muted: Bool) {
        if muted { sessions.insert(Self.key(producerId, sessionId)) } else { sessions.remove(Self.key(producerId, sessionId)) }
    }

    /// The relay's `mutes`: `{all, workspaces: [{producerId, workspaceId}], sessions: [{producerId, sessionId}]}`.
    public struct Wire: Decodable, Sendable {
        public struct W: Decodable, Sendable { public var producerId: String; public var workspaceId: String }
        public struct S: Decodable, Sendable { public var producerId: String; public var sessionId: String }
        public var all: Bool?
        public var workspaces: [W]?
        public var sessions: [S]?

        private enum CodingKeys: String, CodingKey { case all, workspaces, sessions }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            all = c.lenient(Bool.self, .all)
            workspaces = c.lossyList(W.self, .workspaces)
            sessions = c.lossyList(S.self, .sessions)
        }
    }

    public init(wire: Wire) {
        all = wire.all ?? false
        for w in wire.workspaces ?? [] { workspaces.insert(Self.key(w.producerId, w.workspaceId)) }
        for s in wire.sessions ?? [] { sessions.insert(Self.key(s.producerId, s.sessionId)) }
    }
}

/// Request body for `PUT /api/push/mute`.
public enum MuteRequest: Equatable, Sendable, Encodable {
    case workspace(producerId: String, id: String, muted: Bool)
    case session(producerId: String, id: String, muted: Bool)
    case all(muted: Bool)

    private enum CodingKeys: String, CodingKey { case kind, producerId, id, muted }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .workspace(let producerId, let id, let muted):
            try c.encode("workspace", forKey: .kind)
            try c.encode(producerId, forKey: .producerId)
            try c.encode(id, forKey: .id)
            try c.encode(muted, forKey: .muted)
        case .session(let producerId, let id, let muted):
            try c.encode("session", forKey: .kind)
            try c.encode(producerId, forKey: .producerId)
            try c.encode(id, forKey: .id)
            try c.encode(muted, forKey: .muted)
        case .all(let muted):
            try c.encode("all", forKey: .kind)
            try c.encode(muted, forKey: .muted)
        }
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
