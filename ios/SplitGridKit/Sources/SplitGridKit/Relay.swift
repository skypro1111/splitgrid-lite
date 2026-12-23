import Foundation

// The viewer socket: `wss://<relay>/ws/viewer` with `Authorization: Bearer <access token>`, reconnecting with backoff
// (remote/app/components/useRelay.ts). A refused upgrade (HTTP 401) makes the next attempt refresh the token first;
// when the sign-in is over the client stops at `signedOut`.

/// Where the viewer socket goes, and how it signs in.
public enum RelayTarget: Sendable, Equatable {
    /// A real relay over TLS, with the WorkOS access token.
    case authenticated(URL)
    /// Dev mode: a relay on this machine (`DEV_FAKE_AUTH=1`) over plain ws, with the bearer token `dev`.
    case dev(URL)

    public var socketURL: URL {
        switch self {
        case .authenticated(let u), .dev(let u): u
        }
    }

    public static let devToken = "dev"
}

public enum RelayURLError: Error, Equatable, Sendable, CustomStringConvertible {
    case invalid
    /// Plain http/ws outside dev mode, or to a host other than localhost.
    case insecure

    public var description: String {
        switch self {
        case .invalid: "Enter the relay's address, like https://stream.splitgrid.dev."
        case .insecure: "The relay must use https. Plain http is allowed only for localhost in dev mode."
        }
    }
}

public let defaultRelayURL = "https://stream.splitgrid.dev"

/// The socket for a relay address the person typed. A real token only ever goes over TLS; `dev` only to localhost.
public func relayTarget(_ address: String, devMode: Bool) throws(RelayURLError) -> RelayTarget {
    let text = jsTrim(address)
    guard let url = URL(string: text), let scheme = url.scheme?.lowercased(), let host = url.host(percentEncoded: false), !host.isEmpty else {
        throw .invalid
    }
    var c = URLComponents()
    c.host = host
    c.port = url.port
    c.path = "/ws/viewer"
    switch scheme {
    case "https", "wss":
        c.scheme = "wss"
        guard let u = c.url else { throw .invalid }
        return .authenticated(u)
    case "http", "ws":
        guard devMode, host.lowercased() == "localhost" else { throw .insecure }
        c.scheme = "ws"
        guard let u = c.url else { throw .invalid }
        return .dev(u)
    default:
        throw .invalid
    }
}

/// Seconds before reconnect attempt `attempt` (1, 2, …): 1 s doubling up to 15 s, ±25 % jitter (`random` in 0..<1).
public func backoffDelay(attempt: Int, random: Double) -> Double {
    min(15, 0.5 * pow(2, Double(min(attempt, 5)))) * (0.75 + random * 0.5)
}

/// What the client needs for one connection attempt.
public enum RelayCredentials: Sendable, Equatable {
    case ready(url: URL, token: String)
    /// The sign-in is over: stop until the person signs in again.
    case signedOut
    /// Could not get a token now (offline, WorkOS unreachable): try again later.
    case unavailable(String)
}

public enum RelayEvent: Sendable, Equatable {
    case status(ConnStatus)
    case message(ToViewer)
    /// Why the last attempt failed, for the UI (nil once connected).
    case problem(String?)
}

/// One viewer socket at a time, reconnecting until stopped. Main-actor bound; the URLSession callbacks hop over.
@MainActor
public final class RelayClient {
    public typealias CredentialSource = @Sendable (_ forceRefresh: Bool) async -> RelayCredentials

    private let credentials: CredentialSource
    private let onEvent: @MainActor (RelayEvent) -> Void
    private let session: URLSession
    private let delegate = SocketDelegate()

    private var task: URLSessionWebSocketTask?
    private var opened = false
    private var stopped = true
    private var connecting = false
    private var attempt = 0
    private var forceRefresh = false
    private var retryTask: Task<Void, Never>?
    private var pingTask: Task<Void, Never>?

    /// Largest frame accepted: the relay sends ≤1 MiB per producer frame, but snapshots and wrapped frames can be
    /// bigger, and URLSession's default (1 MiB) would drop them.
    public static let maxMessageBytes = 64 * 1024 * 1024
    static let pingEvery: Duration = .seconds(25)

    public init(credentials: @escaping CredentialSource, onEvent: @escaping @MainActor (RelayEvent) -> Void) {
        self.credentials = credentials
        self.onEvent = onEvent
        let config = URLSessionConfiguration.default
        config.waitsForConnectivity = false
        config.timeoutIntervalForRequest = 20
        session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
        delegate.onOpen = { [weak self] t in Task { @MainActor in self?.didOpen(t) } }
        delegate.onClose = { [weak self] t, status in Task { @MainActor in self?.didClose(t, httpStatus: status) } }
    }

    public var isOpen: Bool { opened }

    /// Starts connecting (no-op while running).
    public func start() {
        guard stopped else { return }
        stopped = false
        attempt = 0
        connect()
    }

    /// Closes the socket and stops reconnecting.
    public func stop() {
        stopped = true
        retryTask?.cancel()
        retryTask = nil
        pingTask?.cancel()
        pingTask = nil
        let t = task
        task = nil
        opened = false
        connecting = false
        t?.cancel(with: .goingAway, reason: nil)
    }

    /// Back in the foreground: a socket that survived suspension is checked with a ping, and a client waiting for
    /// its next attempt tries at once.
    public func resume() {
        guard !stopped else { return }
        if let t = task, opened {
            let check = Task { @MainActor [weak self] in
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled, let self, self.task === t else { return }
                t.cancel(with: .goingAway, reason: nil)
                self.didClose(t, httpStatus: nil)
            }
            t.sendPing { [weak self] error in
                Task { @MainActor in
                    check.cancel()
                    if error != nil, let self, self.task === t { self.didClose(t, httpStatus: nil) }
                }
            }
            return
        }
        if task == nil && !connecting {
            retryTask?.cancel()
            retryTask = nil
            attempt = 0
            connect()
        }
    }

    /// Sends a message; false when the socket is not open.
    @discardableResult
    public func send(_ msg: ViewerMsg) -> Bool {
        guard opened, let t = task else { return false }
        t.send(.string(msg.encodedString())) { [weak self] error in
            guard error != nil else { return }
            Task { @MainActor in
                if let self, self.task === t { self.didClose(t, httpStatus: nil) }
            }
        }
        return true
    }

    private func connect() {
        guard !stopped, task == nil, !connecting else { return }
        connecting = true
        let force = forceRefresh
        forceRefresh = false
        Task { @MainActor [weak self] in
            guard let self else { return }
            let cred = await self.credentials(force)
            self.connecting = false
            guard !self.stopped, self.task == nil else { return }
            switch cred {
            case .signedOut:
                self.stopped = true
                self.onEvent(.status(.signedOut))
            case .unavailable(let why):
                self.onEvent(.problem(why))
                self.onEvent(.status(.reconnecting))
                self.scheduleRetry()
            case .ready(let url, let token):
                var req = URLRequest(url: url)
                req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
                let t = self.session.webSocketTask(with: req)
                t.maximumMessageSize = Self.maxMessageBytes
                self.task = t
                self.opened = false
                t.resume()
                self.receive(t)
            }
        }
    }

    private func receive(_ t: URLSessionWebSocketTask) {
        Task { @MainActor [weak self] in
            while true {
                let msg: URLSessionWebSocketTask.Message
                do {
                    msg = try await t.receive()
                } catch {
                    self?.didClose(t, httpStatus: (t.response as? HTTPURLResponse)?.statusCode)
                    return
                }
                guard let self, self.task === t else { return }
                if case .string(let text) = msg, let m = ToViewer.decode(text) { self.onEvent(.message(m)) }
            }
        }
    }

    private func didOpen(_ t: URLSessionWebSocketTask) {
        guard task === t, !opened else { return }
        opened = true
        attempt = 0
        onEvent(.problem(nil))
        onEvent(.status(.open))
        pingTask?.cancel()
        pingTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: Self.pingEvery)
                guard !Task.isCancelled, let self, self.task === t else { return }
                t.sendPing { [weak self] error in
                    guard error != nil else { return }
                    Task { @MainActor in
                        if let self, self.task === t { self.didClose(t, httpStatus: nil) }
                    }
                }
            }
        }
    }

    private func didClose(_ t: URLSessionWebSocketTask, httpStatus: Int?) {
        guard task === t else { return }
        task = nil
        let wasOpen = opened
        opened = false
        pingTask?.cancel()
        pingTask = nil
        t.cancel(with: .goingAway, reason: nil)
        if stopped { return }
        if !wasOpen, let s = httpStatus, s != 101 {
            // A refused upgrade: a stale token gets refreshed before the next try.
            if s == 401 { forceRefresh = true }
            onEvent(.problem(Self.refusal(s)))
        }
        onEvent(.status(.reconnecting))
        scheduleRetry()
    }

    static func refusal(_ status: Int) -> String {
        switch status {
        case 401: "The relay refused the sign-in (HTTP 401)."
        case 403: "The relay refused this account or app (HTTP 403)."
        case 503: "The relay can't check sign-ins right now (HTTP 503)."
        default: "The relay refused the connection (HTTP \(status))."
        }
    }

    private func scheduleRetry() {
        guard !stopped else { return }
        attempt += 1
        let delay = backoffDelay(attempt: attempt, random: Double.random(in: 0..<1))
        retryTask?.cancel()
        retryTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            guard !Task.isCancelled, let self else { return }
            self.retryTask = nil
            self.connect()
        }
    }
}

/// URLSession's delegate callbacks, forwarded to the client.
final class SocketDelegate: NSObject, URLSessionWebSocketDelegate, @unchecked Sendable {
    var onOpen: (@Sendable (URLSessionWebSocketTask) -> Void)?
    var onClose: (@Sendable (URLSessionWebSocketTask, Int?) -> Void)?

    func urlSession(_ session: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol protocol: String?) {
        onOpen?(webSocketTask)
    }

    func urlSession(
        _ session: URLSession, webSocketTask: URLSessionWebSocketTask, didCloseWith closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?
    ) {
        onClose?(webSocketTask, nil)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let ws = task as? URLSessionWebSocketTask else { return }
        onClose?(ws, (task.response as? HTTPURLResponse)?.statusCode)
    }
}
