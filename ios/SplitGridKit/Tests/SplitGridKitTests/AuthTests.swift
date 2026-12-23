import Foundation
import Testing
@testable import SplitGridKit

@Suite struct PKCETests {
    @Test func followsRFC7636() {
        // RFC 7636, appendix B.
        let p = PKCE(verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", state: "st")
        #expect(p.challenge == "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
        let a = PKCE.random()
        let b = PKCE.random()
        #expect(a.verifier != b.verifier && a.state != b.state)
        #expect(a.verifier.count >= 43, "RFC 7636 minimum")
        #expect(!"\(a)".contains(a.verifier) && !String(reflecting: a).contains(a.verifier))
    }

    @Test func theAuthorizeURL() {
        let url = authorizeURL(clientId: "client_x", pkce: PKCE(verifier: "v", state: "a+b/c")).absoluteString
        #expect(url.hasPrefix("https://api.workos.com/user_management/authorize?client_id=client_x&"))
        #expect(url.contains("&redirect_uri=workos-auth%3A%2F%2Fcallback&"))
        #expect(url.contains("&response_type=code&"))
        #expect(url.contains("&code_challenge_method=S256&"))
        #expect(url.contains("&provider=authkit&"))
        #expect(url.hasSuffix("&state=a%2Bb%2Fc"))
        #expect(authorizeURL(pkce: PKCE(verifier: "v", state: "s")).absoluteString.contains("client_id=client_01KVBN9K9JT08JJAV7AAW53B18&"))
    }

    @Test func callbackURLs() {
        #expect(parseCallback("workos-auth://callback?code=01ABC&state=a%2Bb%2Fc") == AuthCallback(code: "01ABC", state: "a+b/c"))
        #expect(parseCallback("WORKOS-AUTH://callback/?error=access_denied&state=s#frag") == AuthCallback(state: "s", error: "access_denied"))
        #expect(parseCallback("workos-auth://callback?error=a+b%zz") == AuthCallback(error: "a b%zz"))
        #expect(parseCallback("workos-auth://other?code=1") == nil)
        #expect(parseCallback("https://callback?code=1") == nil)
        #expect(parseCallback("not a url") == nil)
        #expect(parseCallback("workos-auth://callback") == AuthCallback())
    }

    @Test func aCallbackMustAnswerThisLogin() throws {
        let p = PKCE(verifier: "v", state: "st")
        #expect(try codeFromCallback("workos-auth://callback?code=C&state=st", pkce: p) == "C")
        #expect(throws: LoginError.unknownState) { try codeFromCallback("workos-auth://callback?code=C&state=other", pkce: p) }
        #expect(throws: LoginError.unknownState) { try codeFromCallback("workos-auth://callback?code=C", pkce: p) }
        #expect(throws: LoginError.denied("access_denied")) { try codeFromCallback("workos-auth://callback?error=access_denied&state=st", pkce: p) }
        #expect(throws: LoginError.denied("no code")) { try codeFromCallback("workos-auth://callback?state=st", pkce: p) }
    }
}

func jwt(exp: Int) -> String { "h.\(base64url(Data(#"{"sub":"user_1","exp":\#(exp)}"#.utf8))).s" }

@Suite struct TokenTests {
    @Test func expiryAndRefreshDecisions() {
        #expect(jwtExp(jwt(exp: 1000)) == 1000)
        #expect(!needsRefresh(jwt(exp: 1000), nowSecs: 900))
        #expect(needsRefresh(jwt(exp: 1000), nowSecs: 950), "inside the margin")
        #expect(needsRefresh("garbage", nowSecs: 0), "unreadable counts as expired")
        // A payload whose base64 needs padding back.
        let odd = "h.\(base64url(Data(#"{"exp":12}"#.utf8))).s"
        #expect(jwtExp(odd) == 12)
    }

    @Test func tokenEndpointAnswers() throws {
        #expect(classify(status: 200, body: Data("{}".utf8)) == nil)
        #expect(classify(status: 400, body: Data(#"{"error":"invalid_grant"}"#.utf8)) == .terminal("HTTP 400: invalid_grant"))
        #expect(classify(status: 401, body: Data()) == .terminal("HTTP 401"))
        for s in [408, 429, 500, 502, 503, 504] {
            guard case .transient = classify(status: s, body: Data()) else { Issue.record("\(s) should be transient"); continue }
        }
        let body = Data(#"{"access_token":"a1","refresh_token":"r1","user":{"id":"user_1","email":"e@x","first_name":"F","last_name":null}}"#.utf8)
        let got = try parseTokens(body, previous: nil).get()
        #expect(got.accessToken == "a1" && got.refreshToken == "r1" && got.user.firstName == "F" && got.user.lastName == nil)
        #expect(got.user.display == "F <e@x>")
        // A refresh: the new (rotated) refresh token, the user kept.
        let rotated = try parseTokens(Data(#"{"access_token":"a2","refresh_token":"r2"}"#.utf8), previous: got.user).get()
        #expect(rotated.refreshToken == "r2" && rotated.user.id == "user_1")
        #expect(throws: TokenError.transient("unreadable token response")) { try parseTokens(Data(#"{"access_token":"a2"}"#.utf8), previous: got.user).get() }
        #expect(throws: TokenError.transient("unreadable token response")) { try parseTokens(Data("<html>".utf8), previous: got.user).get() }
        // Tokens never show in output.
        #expect(!"\(got)".contains("a1") && !String(reflecting: got).contains("r1"))
        var dumped = ""
        dump(got, to: &dumped)
        #expect(!dumped.contains("a1") && !dumped.contains("r1"))
    }
}

/// A scripted token endpoint.
actor FakeHTTP: HTTPPoster {
    var answers: [(Int, String)]
    var bodies: [[String: String]] = []
    var gate: CheckedContinuation<Void, Never>?
    var holding = false
    var failNetwork = false

    init(_ answers: [(Int, String)]) { self.answers = answers }

    func hold() { holding = true }
    func release() {
        holding = false
        gate?.resume()
        gate = nil
    }
    func setNetworkDown(_ down: Bool) { failNetwork = down }
    var calls: Int { bodies.count }

    func postJSON(_ url: URL, body: Data) async throws -> (Int, Data) {
        bodies.append((try? JSONSerialization.jsonObject(with: body) as? [String: String]) ?? [:])
        if holding { await withCheckedContinuation { gate = $0 } }
        if failNetwork { throw URLError(.notConnectedToInternet) }
        let (s, b) = answers.isEmpty ? (500, "") : answers.removeFirst()
        return (s, Data(b.utf8))
    }
}

func tokens(_ access: String, _ refresh: String) -> String { #"{"access_token":"\#(access)","refresh_token":"\#(refresh)"}"# }

@Suite struct AuthClientTests {
    let user = AuthUser(id: "user_1", email: "e@x")
    let now: @Sendable () -> Date = { Date(timeIntervalSince1970: 1000) }

    @Test func signsInWithTheCodeAndVerifier() async throws {
        let store = MemoryTokenStore()
        let http = FakeHTTP([(200, #"{"access_token":"\#(jwt(exp: 5000))","refresh_token":"r1","user":{"id":"user_1","email":"e@x"}}"#)])
        let auth = AuthClient(store: store, http: http, clientId: "client_x", now: now)
        let u = try await auth.signIn(code: "C", verifier: "V")
        #expect(u.id == "user_1")
        #expect(await http.bodies == [["client_id": "client_x", "grant_type": "authorization_code", "code": "C", "code_verifier": "V"]])
        #expect(try await auth.accessToken() == jwt(exp: 5000))
        #expect(await http.calls == 1, "a good token is used as is")
    }

    @Test func refreshesAnExpiringTokenAndSavesTheRotatedPair() async throws {
        let store = MemoryTokenStore(StoredAuth(accessToken: jwt(exp: 1030), refreshToken: "r1", user: user))
        let http = FakeHTTP([(200, tokens(jwt(exp: 9000), "r2"))])
        let auth = AuthClient(store: store, http: http, clientId: "client_x", now: now)
        #expect(try await auth.accessToken() == jwt(exp: 9000))
        #expect(await http.bodies == [["client_id": "client_x", "grant_type": "refresh_token", "refresh_token": "r1"]])
        #expect(store.load()?.refreshToken == "r2")
        #expect(store.load()?.user == user)
    }

    @Test func forceRefreshesAGoodLookingToken() async throws {
        let store = MemoryTokenStore(StoredAuth(accessToken: jwt(exp: 9000), refreshToken: "r1", user: user))
        let http = FakeHTTP([(200, tokens("fresh", "r2"))])
        let auth = AuthClient(store: store, http: http, now: now)
        #expect(try await auth.accessToken(force: true) == "fresh")
    }

    @Test func onlyATerminalAnswerEndsTheSignIn() async throws {
        let store = MemoryTokenStore(StoredAuth(accessToken: "expired", refreshToken: "r1", user: user))
        let http = FakeHTTP([(503, ""), (200, "not json"), (400, #"{"error":"invalid_grant"}"#)])
        let auth = AuthClient(store: store, http: http, now: now)
        await #expect(throws: TokenError.transient("HTTP 503")) { try await auth.accessToken() }
        #expect(store.load() != nil)
        await #expect(throws: TokenError.transient("unreadable token response")) { try await auth.accessToken() }
        #expect(store.load() != nil)
        await http.setNetworkDown(true)
        await #expect(throws: TokenError.self) { try await auth.accessToken() }
        #expect(store.load() != nil, "offline keeps it")
        await http.setNetworkDown(false)
        await #expect(throws: TokenError.terminal("HTTP 400: invalid_grant")) { try await auth.accessToken() }
        #expect(store.load() == nil)
        await #expect(throws: TokenError.terminal("not signed in")) { try await auth.accessToken() }
    }

    @Test func concurrentCallersShareOneRefresh() async throws {
        let store = MemoryTokenStore(StoredAuth(accessToken: "expired", refreshToken: "r1", user: user))
        let http = FakeHTTP([(200, tokens("a2", "r2")), (400, #"{"error":"invalid_grant"}"#)])
        await http.hold()
        let auth = AuthClient(store: store, http: http, now: now)
        async let a = auth.accessToken()
        async let b = auth.accessToken()
        async let c = auth.accessToken()
        while await http.calls < 1 { await Task.yield() }
        try await Task.sleep(for: .milliseconds(50))
        await http.release()
        let got = try await [a, b, c]
        #expect(got == ["a2", "a2", "a2"])
        #expect(await http.calls == 1, "the rotating refresh token is spent once")
        #expect(store.load()?.refreshToken == "r2")
    }

    @Test func aRefreshFinishingAfterSignOutDoesNotWriteBack() async throws {
        let store = MemoryTokenStore(StoredAuth(accessToken: "expired", refreshToken: "r1", user: user))
        let http = FakeHTTP([(200, tokens("a2", "r2"))])
        await http.hold()
        let auth = AuthClient(store: store, http: http, now: now)
        let pending = Task { try await auth.accessToken() }
        while await http.calls < 1 { await Task.yield() }
        await auth.signOut()
        await http.release()
        await #expect(throws: TokenError.terminal("signed out")) { try await pending.value }
        #expect(store.load() == nil)
        #expect(await auth.isSignedIn == false)
    }
}
