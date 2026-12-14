import Foundation
import Observation
import SplitGridKit
import UIKit

/// A screen of the navigation stack.
enum Route: Hashable {
    case window(String)
    case workspace(producerId: String, workspaceId: String)
    case session(Selection)
}

/// The tabs at the bottom of the screen.
enum AppTab: Hashable {
    case home, devices, settings
}

enum AuthPhase: Equatable {
    /// Reading the Keychain.
    case unknown
    case signedOut
    case signedIn(AuthUser?)
    /// Dev mode against a local relay: no sign-in.
    case dev
}

/// The app's state: the relay socket and its view state, the sign-in, navigation, and the flows the web keeps in
/// React effects (following a pane, "New agent", backlogs, notifications).
@MainActor
@Observable
final class AppModel {
    let settings: AppSettings
    let auth: AuthClient
    let notifier: Notifier

    private(set) var view = ViewState()
    var tab: AppTab = .home
    /// Each tab's navigation stack (Settings has none).
    var homePath: [Route] = []
    var devicesPath: [Route] = []
    /// The shown tab's stack.
    var path: [Route] {
        get {
            switch tab {
            case .home: homePath
            case .devices: devicesPath
            case .settings: []
            }
        }
        set {
            switch tab {
            case .home: homePath = newValue
            case .devices: devicesPath = newValue
            case .settings: break
            }
        }
    }
    /// The tab bar steps aside while a list is scrolled (it comes back at the end of the list), while the keyboard
    /// is up, and inside a session. Every screen of a stack sets the bar from this one value: a root screen's
    /// `.visible` would otherwise win over a pushed chat's `.hidden`.
    var scrollHidesTabBar = false
    var keyboardShown = false
    var tabBarHidden: Bool { scrollHidesTabBar || keyboardShown || selection != nil }
    private(set) var authPhase: AuthPhase = .unknown
    /// Why connecting failed last (nil once connected).
    private(set) var problem: String?
    private(set) var settingsError: String?
    var loginError: String?
    var signingIn = false
    /// Ticks every few seconds: ages in the lists, command timeouts and the "New agent" hints.
    private(set) var now = Date()
    private(set) var spawns = SpawnTracker()
    /// The last command sent from each session's chat, by `itemKey`.
    private(set) var lastCmdBySession: [String: String] = [:]
    /// The last prompt sent from each session's chat, by `itemKey`, shown until the transcript has it.
    private(set) var sentPrompts: [String: SentPrompt] = [:]
    /// Debug: a draft to put in the composer (launch argument `-SGDraft`).
    var debugDraft: String?
    /// Debug: a sheet to present (`present:` step of `-SGSteps`): folder, rename, new, settings.
    var debugPresent: String?

    /// Files the agents named, being fetched or shown (FileViews.swift).
    let files = FileFetcher()

    @ObservationIgnored private var relay: RelayClient?
    /// Where the socket goes, for `/api/file` on the same relay.
    @ObservationIgnored private var target: RelayTarget?
    @ObservationIgnored private var follower = PaneFollower()
    @ObservationIgnored private var backlog = BacklogRequests()
    @ObservationIgnored private var ticker: Task<Void, Never>?
    @ObservationIgnored private var cmdSeq = 0
    @ObservationIgnored private var appActive = true
    @ObservationIgnored var debugScript: DebugScript?

    init(settings: AppSettings = AppSettings(), store: TokenStore = KeychainTokenStore()) {
        self.settings = settings
        auth = AuthClient(store: store)
        notifier = Notifier()
        notifier.onOpen = { [weak self] sel in self?.openFromNotification(sel) }
        files.model = self
        FileFetcher.removeLeftovers()
    }

    /// A request for a file an item lists (`/api/file`), signed like the socket; nil when not connected to a relay
    /// or the sign-in can't give a token.
    func fileRequest(_ file: ItemFile, _ sel: Selection, forceRefresh: Bool = false) async -> URLRequest? {
        guard let target, let url = target.fileURL(producerId: sel.producerId, sessionId: sel.sessionId, path: file.path) else { return nil }
        let token: String
        switch target {
        case .dev: token = RelayTarget.devToken
        case .authenticated:
            guard let t = try? await auth.accessToken(force: forceRefresh) else { return nil }
            token = t
        }
        var req = URLRequest(url: url)
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        req.timeoutInterval = 60
        return req
    }

    // ── Lifecycle ───────────────────────────────────────────────────────────

    func start() {
        ticker?.cancel()
        ticker = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                self?.tick()
            }
        }
        Task { await reconfigure() }
    }

    /// (Re)builds the relay client for the current settings and sign-in.
    func reconfigure() async {
        relay?.stop()
        relay = nil
        target = nil
        view = ViewState()
        follower = PaneFollower()
        backlog = BacklogRequests()
        settingsError = nil
        problem = nil
        let target: RelayTarget
        do {
            target = try relayTarget(settings.relayURL, devMode: settings.devMode)
        } catch {
            settingsError = error.description
            authPhase = await auth.isSignedIn ? .signedIn(await auth.user) : .signedOut
            return
        }
        switch target {
        case .dev:
            authPhase = .dev
        case .authenticated:
            guard await auth.isSignedIn else {
                authPhase = .signedOut
                return
            }
            authPhase = .signedIn(await auth.user)
        }
        self.target = target
        let auth = self.auth
        let client = RelayClient(
            credentials: { force in
                switch target {
                case .dev(let url):
                    return .ready(url: url, token: RelayTarget.devToken)
                case .authenticated(let url):
                    do throws(TokenError) {
                        return .ready(url: url, token: try await auth.accessToken(force: force))
                    } catch {
                        switch error {
                        case .terminal: return .signedOut
                        case .transient(let why): return .unavailable("Couldn't refresh the sign-in: \(why)")
                        }
                    }
                }
            },
            onEvent: { [weak self] event in self?.handle(event) })
        relay = client
        client.start()
    }

    func scenePhaseChanged(active: Bool) {
        appActive = active
        notifier.appActive = active
        if active {
            now = Date()
            relay?.resume()
        }
    }

    // ── Sign-in ─────────────────────────────────────────────────────────────

    /// Finishes a login from the browser sheet's callback URL.
    func completeLogin(callback: URL, pkce: PKCE) async {
        defer { signingIn = false }
        do {
            let code = try codeFromCallback(callback.absoluteString, pkce: pkce)
            try await auth.signIn(code: code, verifier: pkce.verifier)
            loginError = nil
            await reconfigure()
        } catch let e as LoginError {
            switch e {
            case .unknownState: loginError = "The sign-in answer didn't match this login. Try again."
            case .denied(let why): loginError = why == "access_denied" ? "Sign-in was cancelled." : "Sign-in failed: \(why)."
            }
        } catch let e as TokenError {
            switch e {
            case .terminal(let why): loginError = "WorkOS refused the sign-in (\(why)). Try again."
            case .transient(let why): loginError = "Couldn't reach WorkOS (\(why)). Check the connection and try again."
            }
        } catch {
            loginError = "Sign-in failed."
        }
    }

    func signOut() async {
        await auth.signOut()
        resetPaths()
        await reconfigure()
    }

    func applySettings(relayURL: String, devMode: Bool) async {
        settings.relayURL = relayURL
        settings.devMode = devMode
        resetPaths()
        await reconfigure()
    }

    // ── Relay events ────────────────────────────────────────────────────────

    private func handle(_ event: RelayEvent) {
        switch event {
        case .problem(let p):
            problem = p
        case .status(let st):
            if st == .signedOut {
                authPhase = .signedOut
                loginError = "Your sign-in ended. Sign in again."
            }
            apply(.status(st))
        case .message(let m):
            var previous: Session?
            if case .fwd(let pid, .session(let s)) = m {
                previous = view.producers[pid]?.sessions.first { $0.id == s.id }
            }
            apply(.msg(m))
            if case .fwd(let pid, .session(let s)) = m, let alert = sessionAlert(previous: previous, next: s) {
                let sel = Selection(producerId: pid, sessionId: s.id)
                if !(appActive && selection == sel) && settings.notify {
                    notifier.post(alert, session: s, windowName: view.producers[pid]?.envName ?? "", selection: sel)
                }
            }
            if case .snapshot = m { debugScript?.snapshotArrived(self) }
        }
    }

    private func apply(_ action: ViewAction) {
        view = viewReducer(view, action)
        afterChange()
    }

    /// The web's effects: follow the pane, open what a spawn started, ask for the selected session's backlog.
    private func afterChange() {
        if let moved = follower.settle(selection: selection, producers: view.producers) { setTop(moved, push: false) }
        let r = spawns.tick(now: Date().timeIntervalSince1970 * 1000, producers: view.producers, cmds: view.cmds)
        for sel in r.open {
            setTop(sel, push: true)
            _ = follower.settle(selection: selection, producers: view.producers)
        }
        if backlog.shouldOpen(selection, in: view), let sel = selection {
            relay?.send(.open(producerId: sel.producerId, sessionId: sel.sessionId))
        }
    }

    private func tick() {
        now = Date()
        afterChange()
    }

    // ── Navigation ──────────────────────────────────────────────────────────

    /// The session on screen: the top of the stack.
    var selection: Selection? {
        if case .session(let s)? = path.last { return s }
        return nil
    }

    /// Opens a session: replaces the chat on top (following a pane), or pushes it.
    func show(_ sel: Selection, push: Bool) {
        setTop(sel, push: push)
        afterChange()
    }

    private func setTop(_ sel: Selection, push: Bool) {
        if case .session? = path.last {
            path[path.count - 1] = .session(sel)
        } else if push {
            path.append(.session(sel))
        }
    }

    /// Opens a session on Home, as from a notification: Back goes to the recent sessions.
    func openFromNotification(_ sel: Selection) {
        guard view.producers[sel.producerId]?.sessions.contains(where: { $0.id == sel.sessionId }) == true else { return }
        tab = .home
        homePath = [.session(sel)]
        afterChange()
    }

    /// Another screen or tab: its list starts with the tab bar shown.
    func pathChanged() {
        scrollHidesTabBar = false
        afterChange()
    }

    private func resetPaths() {
        homePath = []
        devicesPath = []
    }

    // ── Derived state ───────────────────────────────────────────────────────

    var devices: [DeviceNode] { buildTree(view.producers) }
    var totalWaiting: Int { devices.reduce(0) { $0 + $1.waiting } }

    func env(_ pid: String) -> EnvNode? { devices.lazy.flatMap(\.envs).first { $0.producer.producerId == pid } }

    func session(_ sel: Selection) -> Session? { view.producers[sel.producerId]?.sessions.first { $0.id == sel.sessionId } }

    func canControl(_ pid: String) -> Bool {
        guard let p = view.producers[pid] else { return false }
        return p.online && p.control
    }

    var connected: Bool { view.status == .open }

    // ── Commands ────────────────────────────────────────────────────────────

    private func newCmdId() -> String {
        cmdSeq += 1
        return "i\(String(Int(Date().timeIntervalSince1970 * 1000), radix: 36))\(String(cmdSeq, radix: 36))"
    }

    /// Sends a command; its id, or nil when the socket is not open.
    @discardableResult
    func send(_ body: CmdBody, producerId: String, sessionId: String? = nil) -> String? {
        let id = newCmdId()
        guard relay?.send(.command(id: id, producerId: producerId, sessionId: sessionId, body: body)) == true else { return nil }
        apply(.cmdSent(id: id, action: body.action, at: Date().timeIntervalSince1970 * 1000))
        return id
    }

    /// A command from a session's chat (prompt, interrupt, answers, close pane).
    @discardableResult
    func sendFromChat(_ body: CmdBody, _ sel: Selection) -> String? {
        let id = send(body, producerId: sel.producerId, sessionId: sel.sessionId)
        if let id {
            lastCmdBySession[sel.key] = id
            if case .prompt(let text) = body {
                sentPrompts[sel.key] = SentPrompt(text: text, cmdId: id, items: view.items[sel.key] ?? [])
            }
        }
        return id
    }

    /// A workspace or folder command whose outcome a form follows.
    func track(_ body: CmdBody, producerId: String) -> TrackedCmd {
        let id = send(body, producerId: producerId)
        return TrackedCmd(id: id, action: body.action, at: Date().timeIntervalSince1970 * 1000, opens: view.opens)
    }

    func phase(_ t: TrackedCmd?) -> TrackedCmd.Phase? {
        t?.phase(in: view, now: now.timeIntervalSince1970 * 1000)
    }

    func spawn(producerId: String, workspaceId: String, launcher: String) {
        let id = send(.spawn(workspaceId: workspaceId, launcher: launcher), producerId: producerId)
        spawns.start(
            producerId: producerId, workspaceId: workspaceId, launcher: launcher, cmdId: id, at: Date().timeIntervalSince1970 * 1000,
            producers: view.producers)
        afterChange()
    }

    func dismissSpawn(_ key: String) { spawns.dismiss(key) }

    func spawnStatus(producerId: String, workspaceId: String) -> (launcher: String, status: SpawnStatus)? {
        let key = spawnKey(producerId, workspaceId)
        guard let sp = spawns.spawns[key] else { return nil }
        return (sp.launcher, spawns.status(sp, cmds: view.cmds))
    }

    func lastCmd(for sel: Selection) -> (id: String, state: CmdState)? {
        guard let id = lastCmdBySession[sel.key], let st = view.cmds[id] else { return nil }
        return (id, st)
    }
}
