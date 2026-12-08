import CryptoKit
import Foundation

// Signing in to SplitGrid Remote: WorkOS AuthKit with PKCE as a public client, like Lite's src/remote/auth.rs (no
// secret ships in the app). The system browser sheet signs the user in, WorkOS sends the code back to
// `workos-auth://callback`, and the code plus the PKCE verifier buy the tokens.
//
// Refresh tokens rotate on every use (the old one stays valid for a short grace period), so one refresh runs at a
// time and the new pair is saved before the access token is used. Only a 4xx other than 408/429 (`invalid_grant`,
// …) ends the sign-in; network errors, 408, 429, 5xx and unreadable answers keep it and are retried.
// Tokens are never logged: `StoredAuth` hides them from `print`, `dump` and string interpolation.

public enum WorkOS {
    /// The SplitGrid AuthKit application: public, not a secret. Must match the relay's WORKOS_CLIENT_ID.
    public static let clientId = "client_01KVBN9K9JT08JJAV7AAW53B18"
    public static let authorizeURL = "https://api.workos.com/user_management/authorize"
    public static let tokenURL = URL(string: "https://api.workos.com/user_management/authenticate")!
    public static let scheme = "workos-auth"
    public static let redirectURI = "workos-auth://callback"
    /// An access token this close to its expiry is refreshed first.
    public static let refreshMarginSecs: Double = 60
}

// ── PKCE and the authorize URL ──────────────────────────────────────────────

public struct PKCE: Sendable, Equatable {
    public let verifier: String
    public let challenge: String
    public let state: String

    /// A fresh verifier (32 random bytes) and state (16 random bytes), base64url.
    public static func random() -> PKCE {
        PKCE(verifier: base64url(randomBytes(32)), state: base64url(randomBytes(16)))
    }

    /// S256: the challenge is base64url(sha256(verifier)).
    public init(verifier: String, state: String) {
        self.verifier = verifier
        self.state = state
        challenge = base64url(Data(SHA256.hash(data: Data(verifier.utf8))))
    }
}

// The verifier stays out of any output.
extension PKCE: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "PKCE(…)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [:]) }
}

func randomBytes(_ n: Int) -> Data {
    var g = SystemRandomNumberGenerator()
    return Data((0..<n).map { _ in UInt8.random(in: 0...255, using: &g) })
}

public func base64url(_ d: Data) -> String {
    d.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}

public func base64urlDecode(_ s: String) -> Data? {
    var t = s.trimmingCharacters(in: CharacterSet(charactersIn: "=")).replacingOccurrences(of: "-", with: "+")
        .replacingOccurrences(of: "_", with: "/")
    if t.count % 4 == 1 { return nil }
    while t.count % 4 != 0 { t += "=" }
    return Data(base64Encoded: t)
}

public func authorizeURL(clientId: String = WorkOS.clientId, pkce: PKCE) -> URL {
    let params = [
        ("client_id", clientId),
        ("redirect_uri", WorkOS.redirectURI),
        ("response_type", "code"),
        ("provider", "authkit"),
        ("code_challenge", pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", pkce.state),
    ]
    let query = params.map { "\($0.0)=\(percentEncode($0.1))" }.joined(separator: "&")
    return URL(string: "\(WorkOS.authorizeURL)?\(query)")!
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
public func percentEncode(_ s: String) -> String {
    var out = ""
    for b in s.utf8 {
        let c = Character(UnicodeScalar(b))
        if b < 0x80 && (c.isLetter || c.isNumber || "-._~".contains(c)) {
            out.append(c)
        } else {
            out += String(format: "%%%02X", b)
        }
    }
    return out
}

/// Percent-decodes, with `+` as a space (form encoding); a broken escape stays as typed.
public func percentDecode(_ s: String) -> String {
    let bytes = Array(s.utf8)
    var out: [UInt8] = []
    var i = 0
    func hex(_ b: UInt8) -> UInt8? {
        switch b {
        case 0x30...0x39: b - 0x30
        case 0x41...0x46: b - 0x41 + 10
        case 0x61...0x66: b - 0x61 + 10
        default: nil
        }
    }
    while i < bytes.count {
        let b = bytes[i]
        if b == 0x25, i + 2 < bytes.count, let h = hex(bytes[i + 1]), let l = hex(bytes[i + 2]) {
            out.append(h * 16 + l)
            i += 3
            continue
        }
        out.append(b == 0x2B ? 0x20 : b)
        i += 1
    }
    return String(decoding: out, as: UTF8.self)
}

// ── The callback ────────────────────────────────────────────────────────────

public struct AuthCallback: Sendable, Equatable {
    public var code: String?
    public var state: String?
    public var error: String?
    public init(code: String? = nil, state: String? = nil, error: String? = nil) {
        self.code = code
        self.state = state
        self.error = error
    }
}

/// `workos-auth://callback?code=…&state=…` → its parameters; nil for any other URL.
public func parseCallback(_ url: String) -> AuthCallback? {
    guard let sep = url.range(of: "://") else { return nil }
    guard url[..<sep.lowerBound].lowercased() == WorkOS.scheme else { return nil }
    let rest = url[sep.upperBound...].split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first ?? ""
    let parts = rest.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
    var host = String(parts.first ?? "")
    while host.hasSuffix("/") { host.removeLast() }
    guard host.lowercased() == "callback" else { return nil }
    var cb = AuthCallback()
    let query = parts.count > 1 ? parts[1] : ""
    for pair in query.split(separator: "&") where !pair.isEmpty {
        let kv = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
        let v = kv.count > 1 ? percentDecode(String(kv[1])) : ""
        let value = v.isEmpty ? nil : v
        switch percentDecode(String(kv[0])) {
        case "code": cb.code = value
        case "state": cb.state = value
        case "error": cb.error = value
        default: break
        }
    }
    return cb
}

public enum LoginError: Error, Equatable, Sendable {
    /// The callback is for another login (or none): ignore it.
    case unknownState
    /// WorkOS said no (the user cancelled, …), or sent no code.
    case denied(String)
}

/// The code a callback carries for the login started with `pkce`.
public func codeFromCallback(_ url: String, pkce: PKCE) throws(LoginError) -> String {
    guard let cb = parseCallback(url), cb.state == pkce.state else { throw .unknownState }
    if let e = cb.error { throw .denied(e) }
    guard let code = cb.code else { throw .denied("no code") }
    return code
}

// ── Tokens ──────────────────────────────────────────────────────────────────

public struct AuthUser: Sendable, Equatable, Codable {
    public var id: String
    public var email: String
    public var firstName: String?
    public var lastName: String?

    public init(id: String, email: String = "", firstName: String? = nil, lastName: String? = nil) {
        self.id = id
        self.email = email
        self.firstName = firstName
        self.lastName = lastName
    }

    /// "Ada Lovelace <ada@example.com>", or the email alone.
    public var display: String {
        let name = [firstName, lastName].compactMap { $0 }.filter { !jsTrim($0).isEmpty }.joined(separator: " ")
        switch (name.isEmpty, email.isEmpty) {
        case (true, _): return email
        case (false, true): return name
        case (false, false): return "\(name) <\(email)>"
        }
    }
}

public struct StoredAuth: Sendable, Equatable, Codable {
    public var accessToken: String
    public var refreshToken: String
    public var user: AuthUser
    public init(accessToken: String, refreshToken: String, user: AuthUser) {
        self.accessToken = accessToken
        self.refreshToken = refreshToken
        self.user = user
    }
}

// Never print the tokens.
extension StoredAuth: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "StoredAuth(user: \(user.id))" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["user": user.id]) }
}

/// The `exp` claim (seconds) of a JWT, read without verifying it (the relay verifies).
public func jwtExp(_ token: String) -> Double? {
    let parts = token.split(separator: ".", omittingEmptySubsequences: false)
    guard parts.count >= 2, let data = base64urlDecode(String(parts[1])),
        let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any], let exp = obj["exp"] as? NSNumber
    else { return nil }
    let v = exp.doubleValue
    return v >= 0 ? v : nil
}

/// Whether the access token should be refreshed before use (unreadable counts as expired).
public func needsRefresh(_ accessToken: String, nowSecs: Double) -> Bool {
    guard let exp = jwtExp(accessToken) else { return true }
    return nowSecs + WorkOS.refreshMarginSecs >= exp
}

public enum TokenError: Error, Equatable, Sendable {
    /// The sign-in is over (invalid_grant, revoked, …): sign in again.
    case terminal(String)
    /// Try again later; the sign-in stands.
    case transient(String)
}

/// What an answer from the token endpoint means (WorkOS's session-resilience rules); nil when it is a success.
public func classify(status: Int, body: Data) -> TokenError? {
    if (200...299).contains(status) { return nil }
    let obj = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
    let code = (obj?["error"] as? String) ?? (obj?["code"] as? String) ?? ""
    let reason = "HTTP \(status)\(code.isEmpty ? "" : ": ")\(code)"
    switch status {
    case 408, 429, 500...599: return .transient(reason)
    default: return .terminal(reason)
    }
}

/// The tokens and user of a successful answer; a refresh without a user keeps `previous`.
public func parseTokens(_ body: Data, previous: AuthUser?) -> Result<StoredAuth, TokenError> {
    let bad = TokenError.transient("unreadable token response")
    guard let obj = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] else { return .failure(bad) }
    func s(_ k: String) -> String? { (obj[k] as? String).flatMap { $0.isEmpty ? nil : $0 } }
    guard let access = s("access_token"), let refresh = s("refresh_token") else { return .failure(bad) }
    let user: AuthUser
    if let u = obj["user"] as? [String: Any] {
        user = AuthUser(
            id: u["id"] as? String ?? "", email: u["email"] as? String ?? "", firstName: u["first_name"] as? String,
            lastName: u["last_name"] as? String)
    } else if let previous {
        user = previous
    } else {
        return .failure(bad)
    }
    return .success(StoredAuth(accessToken: access, refreshToken: refresh, user: user))
}

// ── Storage and HTTP, injectable ────────────────────────────────────────────

public protocol TokenStore: Sendable {
    func load() -> StoredAuth?
    /// Keep (non-nil) or forget (nil) the tokens.
    func save(_ auth: StoredAuth?) throws
}

/// For tests and previews.
public final class MemoryTokenStore: TokenStore, @unchecked Sendable {
    private let lock = NSLock()
    private var value: StoredAuth?
    public private(set) var saves = 0
    public init(_ value: StoredAuth? = nil) { self.value = value }
    public func load() -> StoredAuth? { lock.withLock { value } }
    public func save(_ auth: StoredAuth?) throws {
        lock.withLock {
            value = auth
            saves += 1
        }
    }
}

public protocol HTTPPoster: Sendable {
    /// POSTs a JSON body; the status and body, or a thrown error for a network failure.
    func postJSON(_ url: URL, body: Data) async throws -> (Int, Data)
}

public struct URLSessionPoster: HTTPPoster {
    public init() {}
    public func postJSON(_ url: URL, body: Data) async throws -> (Int, Data) {
        var req = URLRequest(url: url, timeoutInterval: 20)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        req.httpBody = body
        let (data, resp) = try await URLSession.shared.data(for: req)
        return ((resp as? HTTPURLResponse)?.statusCode ?? 0, data)
    }
}

// ── The sign-in ─────────────────────────────────────────────────────────────

/// Holds the sign-in: exchanges a login's code, hands out a fresh access token (refreshing it when it is about to
/// expire, one refresh at a time), and forgets it on sign-out or when WorkOS ends it.
public actor AuthClient {
    private let store: TokenStore
    private let http: HTTPPoster
    private let clientId: String
    private let now: @Sendable () -> Date
    private var inflight: Task<String, Error>?
    /// Bumped by sign-in and sign-out: a refresh that finishes after one of them must not write its tokens back.
    private var generation = 0

    public init(store: TokenStore, http: HTTPPoster = URLSessionPoster(), clientId: String = WorkOS.clientId, now: @escaping @Sendable () -> Date = Date.init) {
        self.store = store
        self.http = http
        self.clientId = clientId
        self.now = now
    }

    public var user: AuthUser? { store.load()?.user }
    public var isSignedIn: Bool { store.load() != nil }

    private func post(_ body: [String: String]) async throws(TokenError) -> Data {
        let data = (try? JSONSerialization.data(withJSONObject: body)) ?? Data()
        let status: Int
        let text: Data
        do {
            (status, text) = try await http.postJSON(WorkOS.tokenURL, body: data)
        } catch {
            throw .transient("network: \(error.localizedDescription)")
        }
        if let e = classify(status: status, body: text) { throw e }
        return text
    }

    /// Trades a callback's code (and the login's verifier) for tokens, and keeps them.
    @discardableResult
    public func signIn(code: String, verifier: String) async throws(TokenError) -> AuthUser {
        let body = try await post(["client_id": clientId, "grant_type": "authorization_code", "code": code, "code_verifier": verifier])
        let auth = try parseTokens(body, previous: nil).get()
        generation += 1
        inflight = nil
        do { try store.save(auth) } catch { throw .transient("saving the tokens: \(error.localizedDescription)") }
        return auth.user
    }

    /// A usable access token: the stored one, or a refreshed one (saved first). `force` refreshes even a token that
    /// looks good (the relay refused it). `terminal` has already forgotten the sign-in.
    public func accessToken(force: Bool = false) async throws(TokenError) -> String {
        if let t = inflight { return try await Self.wait(t) }
        guard let current = store.load() else { throw .terminal("not signed in") }
        if !force && !needsRefresh(current.accessToken, nowSecs: now().timeIntervalSince1970) { return current.accessToken }
        let gen = generation
        let task = Task { try await self.refresh(current, generation: gen) }
        inflight = task
        defer { if inflight == task { inflight = nil } }
        return try await Self.wait(task)
    }

    private static func wait(_ t: Task<String, Error>) async throws(TokenError) -> String {
        do { return try await t.value } catch let e as TokenError { throw e } catch { throw .transient("\(error)") }
    }

    private func refresh(_ current: StoredAuth, generation gen: Int) async throws(TokenError) -> String {
        let result: Result<StoredAuth, TokenError>
        do {
            let body = try await post(["client_id": clientId, "grant_type": "refresh_token", "refresh_token": current.refreshToken])
            result = parseTokens(body, previous: current.user)
        } catch {
            result = .failure(error)
        }
        // Signed out (or in again) meanwhile: this answer belongs to a sign-in that no longer exists.
        guard gen == generation else { throw .terminal("signed out") }
        switch result {
        case .success(let fresh):
            do { try store.save(fresh) } catch { throw .transient("saving the tokens: \(error.localizedDescription)") }
            return fresh.accessToken
        case .failure(.terminal(let why)):
            try? store.save(nil)
            generation += 1
            throw .terminal(why)
        case .failure(let e):
            throw e
        }
    }

    /// Forgets the sign-in. A refresh finishing later will not write it back.
    public func signOut() {
        generation += 1
        inflight = nil
        try? store.save(nil)
    }
}
