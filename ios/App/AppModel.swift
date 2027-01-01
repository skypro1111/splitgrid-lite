import Foundation
import Observation
import SplitGridKit
import UIKit

/// A screen of the navigation stack.
enum Route: Hashable {
    case window(String)
    case workspace(producerId: String, workspaceId: String)
    case session(Selection)
    case ssh(producerId: String, paneId: String)
    case browser(producerId: String, paneId: String)
}

/// Raw VT byte chunk delivered directly to an open SSH terminal view.
struct TermChunk {
    let data: Data
    let reset: Bool
    let cols: Int?
    let rows: Int?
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
    var tabBarHidden: Bool { scrollHidesTabBar || keyboardShown || selection != nil || activeSsh != nil || activeBrowser != nil }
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
    /// The composers' attachments and their uploads, by `itemKey` (Attach.swift).
    let uploads: UploadQueue
    /// The relay and account attachments are uploaded for (`uploadOrigin(_:_:)`); nil while not connected. Pending
    /// attachments are dropped when it changes, and an upload is signed only for its own origin.
    @ObservationIgnored var uploadOrigin: String?
    /// Text a paste puts into a composer, or a debug send.
    var composerEvent: ComposerEvent?
    /// What the relay says about native pushes, and how it would push an alert now (nil: not at all, or not asked).
    private(set) var nativePush: NativePushInfo?
    private(set) var pushRoute: PushRoute?
    /// Why this phone gets no native pushes though the relay could send them (no permission, no entitlement).
    private(set) var nativePushProblem: String?
    /// The token the relay last took for this connection (cleared with it), so it isn't sent again on every resume.
    @ObservationIgnored private var registeredToken: String?
    /// Counts connections, so a registration answered after a sign-out or a relay switch is ignored.
    @ObservationIgnored private var connectionGen = 0
    /// A session a tapped notification asked for that the relay hasn't shown yet (a cold start), and until when.
    @ObservationIgnored private var pendingLink: (sel: Selection, until: Date)?
    @ObservationIgnored private var focusSentAt = Date.distantPast

    @ObservationIgnored private var relay: RelayClient?
    /// Where the socket goes, for `/api/file` on the same relay.
    @ObservationIgnored private(set) var target: RelayTarget?
    @ObservationIgnored private var follower = PaneFollower()
    @ObservationIgnored private var backlog = BacklogRequests()
    @ObservationIgnored private var ticker: Task<Void, Never>?
    @ObservationIgnored private var cmdSeq = 0
    @ObservationIgnored private var appActive = true
    @ObservationIgnored private var termSinks: [String: (TermChunk) -> Void] = [:]
    @ObservationIgnored private var browserSinks: [String: (BrowserFrame) -> Void] = [:]
    @ObservationIgnored var debugScript: DebugScript?

    /// The phone's cache (ViewCacheStore.swift): the windows' last state and recently opened sessions' items.
    @ObservationIgnored private let cacheStore = ViewCacheStore()
    /// The relay and account the state on screen belongs to (`uploadOriginKey`); nil: nothing to cache.
    @ObservationIgnored private var cacheOrigin: String?
    /// When each window was last seen online, and when sessions were opened (by `itemKey`), ms since 1970.
    @ObservationIgnored private var lastOnline: [String: Double] = [:]
    @ObservationIgnored private var opened: [String: Double] = [:]
    @ObservationIgnored private var openedKey: String?
    @ObservationIgnored private var cacheSave: Task<Void, Never>?
    @ObservationIgnored private var cacheDebounce = SaveDebounce()
    /// Bumped by each clear: a save from before it is dropped.
    @ObservationIgnored private var cacheEpoch = 0

    init(settings: AppSettings = AppSettings(), store: TokenStore = KeychainTokenStore()) {
        self.settings = settings
        auth = AuthClient(store: store)
        notifier = Notifier()
        let ref = ModelRef()
        uploads = UploadQueue(
            uploader: HTTPUploader { t, ext, size, force in
                await ref.model?.signedUpload(t, ext: ext, size: size, forceRefresh: force)
            })
        // A tap may launch the app: the session then opens once the relay shows it.
        notifier.onOpen = { [weak self] sel in self?.open(sel) }
        notifier.isMutedAll = { [weak self] in self?.settings.mutes.all == true }
        RemotePush.shared.onChange = { [weak self] in Task { await self?.syncDevice() } }
        files.model = self
        FileFetcher.removeLeftovers()
        Self.removeAttachLeftovers()
        ref.model = self
        uploads.origin = nil
    }

    /// A request for a file an item lists (`/api/file`), signed like the socket; nil when not connected to a relay
    /// or the sign-in can't give a token.
    func fileRequest(_ file: ItemFile, _ sel: Selection, forceRefresh: Bool = false) async -> URLRequest? {
        guard let target, let url = target.fileURL(producerId: sel.producerId, sessionId: sel.sessionId, path: file.path) else { return nil }
        return await signed(url, forceRefresh: forceRefresh)
    }

    func signed(_ url: URL, forceRefresh: Bool = false) async -> URLRequest? {
        guard let target else { return nil }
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

    // ── Pushes ──────────────────────────────────────────────────────────────

    private func encodeJSON(_ value: some Encodable) -> Data? { try? JSONEncoder().encode(value) }

    /// One `/api/push` call; nil on success, else what went wrong in words.
    private func pushCall(_ method: String, test: Bool = false, device: Bool = false, mute: Bool = false, body: (any Encodable)? = nil) async -> String? {
        guard let url = target?.pushURL(test: test, device: device, mute: mute) else { return "Not connected to a relay." }
        for attempt in 0..<2 {
            guard var req = await signed(url, forceRefresh: attempt > 0) else { return "Sign in again." }
            req.httpMethod = method
            req.timeoutInterval = 20
            if let body {
                req.setValue("application/json", forHTTPHeaderField: "Content-Type")
                req.httpBody = encodeJSON(body)
            }
            let data: Data
            let status: Int
            do {
                let (d, r) = try await URLSession.shared.data(for: req)
                data = d
                status = (r as? HTTPURLResponse)?.statusCode ?? 0
            } catch {
                return "Couldn't reach the relay: \(error.localizedDescription)"
            }
            if status == 401 && attempt == 0 { continue }
            let answer = try? JSONDecoder().decode(PushAnswer.self, from: data)
            guard (200..<300).contains(status) else {
                if status == 404 { return "This relay doesn't send pushes yet." }
                return answer?.error ?? "The relay answered HTTP \(status)."
            }
            // GET and device calls carry the full push state; test and mute answers may only return `{ok, mutes}`.
            if let answer {
                if (!test && !mute) || answer.native != nil || answer.route != nil {
                    nativePush = answer.native
                    pushRoute = answer.route
                    settings.relayPushes = answer.relayPushes
                }
                if let m = answer.mutes, settings.mutes != m { settings.mutes = m }
            }
            return nil
        }
        return "Sign in again."
    }

    /// The relay's push state: native availability, the route, mutes.
    func loadPush() async -> String? { await pushCall("GET") }

    // ── Mutes ───────────────────────────────────────────────────────────────

    /// Current synced mute state (all, workspaces, sessions).
    var mutes: MuteSet { settings.mutes }

    /// The session (or its workspace, or all notifications) is muted: no push and no notification, though it still shows and counts.
    func isMuted(_ producerId: String, _ s: Session) -> Bool { settings.mutes.muted(producerId, s) }
    func isMuted(workspace producerId: String, _ workspaceId: String) -> Bool { settings.mutes.workspaceMuted(producerId, workspaceId) }
    func isMuted(session producerId: String, _ sessionId: String) -> Bool { settings.mutes.sessionMuted(producerId, sessionId) }

    /// Mutes or unmutes all notifications at once here, then at the relay; put back if the relay refuses.
    func setMutedAll(_ muted: Bool) {
        let before = settings.mutes
        settings.mutes.all = muted
        saveMute(.all(muted: muted), before)
    }

    /// Mutes or unmutes a workspace at once here, then at the relay; put back if the relay refuses.
    func setMuted(workspace producerId: String, _ workspaceId: String, _ muted: Bool) {
        let before = settings.mutes
        settings.mutes.setWorkspace(producerId, workspaceId, muted: muted)
        saveMute(.workspace(producerId: producerId, id: workspaceId, muted: muted), before)
    }

    func setMuted(session producerId: String, _ sessionId: String, _ muted: Bool) {
        let before = settings.mutes
        settings.mutes.setSession(producerId, sessionId, muted: muted)
        saveMute(.session(producerId: producerId, id: sessionId, muted: muted), before)
    }

    private func saveMute(_ request: MuteRequest, _ before: MuteSet) {
        Task {
            if let error = await pushCall("PUT", mute: true, body: request) {
                settings.mutes = before
                muteError = error
            }
        }
    }

    /// Why the last mute didn't take (shown once).
    var muteError: String?
    /// Whether the user dismissed the "Update SplitGrid Lite" banner on Recent for this app launch.
    var outdatedBannerDismissed = false
    /// A test push, the way the relay would push an alert now.
    func testPush() async -> String? { await pushCall("POST", test: true) }

    /// After connecting, and when the token or the "Notify me" switch changes: while the relay can push natively
    /// and the person wants notifications, ask iOS for a token and hand it to the relay; otherwise take it back.
    func syncDevice() async {
        guard target != nil, relay != nil else { return }
        let push = RemotePush.shared
        guard nativePush?.available == true else { return }
        guard settings.notify else { return await releaseDevice() }
        guard await notifier.authorize() else {
            nativePushProblem = "Notifications are off for SplitGrid in iOS Settings."
            return await releaseDevice()
        }
        guard let token = push.token else {
            if let f = push.failure {
                nativePushProblem = "This build can't get pushes (\(f))."
            } else {
                push.register()
            }
            return
        }
        nativePushProblem = nil
        guard registeredToken != token else { return }
        let gen = connectionGen
        let error = await pushCall("PUT", device: true, body: ["token": token, "env": push.environment])
        // Signed out or switched relays meanwhile: that teardown already stopped the token.
        guard gen == connectionGen else { return }
        if let error {
            nativePushProblem = error
        } else {
            registeredToken = token
        }
    }

    /// Takes this phone's token back from the relay (best effort, while still signed in) and stops it at Apple's
    /// end, so pushes stop even if the relay never heard.
    private func releaseDevice() async {
        let push = RemotePush.shared
        if let t = registeredToken ?? push.token, target != nil {
            _ = await pushCall("DELETE", device: true, body: ["token": t])
        }
        registeredToken = nil
        // Also with no token in memory (a sign-out right after launch): Apple then answers the relay's next push to
        // the old token with Unregistered, and the relay forgets it.
        push.unregister()
    }

    /// Tells the relay whether the app is in front; repeated while it is, since the relay forgets it after a while.
    private func sendFocus() {
        if relay?.send(.focus(active: appActive)) == true { focusSentAt = Date() }
    }

    /// A session from a notification: now, or once the relay shows it (within 30 s).
    func open(_ sel: Selection) {
        pendingLink = (sel, Date().addingTimeInterval(30))
        openPendingLink()
    }

    private func openPendingLink() {
        guard let p = pendingLink else { return }
        if Date() > p.until {
            pendingLink = nil
            return
        }
        guard view.producers[p.sel.producerId]?.sessions.contains(where: { $0.id == p.sel.sessionId }) == true else { return }
        pendingLink = nil
        openFromNotification(p.sel)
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
        await saveCacheNow()
        cacheOrigin = nil
        lastOnline = [:]
        opened = [:]
        openedKey = nil
        relay?.stop()
        relay = nil
        target = nil
        nativePush = nil
        pushRoute = nil
        nativePushProblem = nil
        registeredToken = nil
        connectionGen += 1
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
            setUploadOrigin(nil)
            return
        }
        switch target {
        case .dev:
            authPhase = .dev
        case .authenticated:
            guard await auth.isSignedIn else {
                // Not signed in (the sign-in was lost or never made): no account's cache stays on the phone.
                await clearCache()
                authPhase = .signedOut
                setUploadOrigin(nil)
                return
            }
            authPhase = .signedIn(await auth.user)
        }
        self.target = target
        let origin: String
        if case .signedIn(let user) = authPhase {
            origin = uploadOriginKey(target, userId: user?.id ?? "")
        } else {
            origin = uploadOriginKey(target, userId: nil)
        }
        setUploadOrigin(origin)
        // The last state, every window offline, before the relay says which are online.
        let gen = connectionGen
        if let cache = await cacheStore.load(origin: origin, now: nowMs) {
            guard gen == connectionGen else { return }
            lastOnline = cache.lastOnline
            opened = cache.opened
            view = viewReducer(view, .restore(cache))
        }
        guard gen == connectionGen else { return }
        cacheOrigin = origin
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
        sendFocus()
        if !active {
            // iOS may end the app while it is in the background: save what is pending now.
            let bg = UIApplication.shared.beginBackgroundTask(withName: "Save cache")
            Task {
                await saveCacheNow()
                if bg != .invalid { UIApplication.shared.endBackgroundTask(bg) }
            }
        }
        if active {
            now = Date()
            relay?.resume()
            // The person may have changed the permission in iOS Settings meanwhile.
            if nativePush?.available == true { Task { await syncDevice() } }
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
        // This phone's pushes are this account's: take the token back while still signed in.
        await releaseDevice()
        await clearCache()
        setUploadOrigin(nil)
        await auth.signOut()
        resetPaths()
        await reconfigure()
    }

    func applySettings(relayURL: String, devMode: Bool) async {
        // The old relay keeps no token of this phone.
        await releaseDevice()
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
                // No sign-in to take the token back from the relay with: stop it at Apple's end.
                RemotePush.shared.unregister()
                registeredToken = nil
                setUploadOrigin(nil)
                // The account's sign-in ended: its cache goes, as on sign-out.
                Task { await clearCache() }
                loginError = "Your sign-in ended. Sign in again."
            }
            apply(.status(st))
            if st == .open {
                sendFocus()
                Task {
                    _ = await loadPush()
                    await syncDevice()
                }
            }
        case .message(let m):
            if case .termData(let pid, let paneId, let data, let reset, let cols, let rows) = m {
                termSinks["\(pid)\n\(paneId)"]?(TermChunk(data: data, reset: reset, cols: cols, rows: rows))
                return
            }
            if case .browserFrame(let frame) = m {
                browserSinks["\(frame.producerId)\n\(frame.paneId)"]?(frame)
                return
            }
            if case .mutes(let mutes) = m {
                // Authoritative sync from relay (from Lite or another phone): update and persist locally, never echo back.
                if settings.mutes != mutes { settings.mutes = mutes }
                return
            }
            // Judged on the state before the message: never for a session a window re-sends while it syncs (PROTOCOL.md),
            // so neither the cache restored at launch nor a sync's re-broadcast notifies.
            let alerting = viewAlert(before: view, m)
            apply(.msg(m))
            if let a = alerting {
                let (sel, s, alert, pid) = (a.selection, a.session, a.alert, a.selection.producerId)
                // In the background the relay's push says it instead, if it pushes; and
                // nothing while the user is looking at that pane on the Mac.
                if !(appActive && selection == sel) && s.watched != true && !isMuted(pid, s) && settings.notify && (appActive || !settings.relayPushes) {
                    let p = view.producers[pid]
                    let workspace = p?.workspaces.first { $0.id == s.workspaceId }?.name ?? ""
                    let lastText = view.items[sel.key]?.last(where: { $0.kind == "assistant" && ($0.text?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false) })?.text ?? s.detail ?? ""
                    notifier.post(alert, session: s, lastText: lastText, windowName: p?.envName ?? "", workspaceName: workspace, selection: sel)
                }
            }
            if case .snapshot = m { debugScript?.snapshotArrived(self) }
        }
    }

    private func apply(_ action: ViewAction) {
        view = viewReducer(view, action)
        afterChange()
        scheduleCacheSave()
    }

    // ── Cache ───────────────────────────────────────────────────────────────

    private var nowMs: Double { Date().timeIntervalSince1970 * 1000 }

    private var nowSec: Double { Date().timeIntervalSince1970 }

    /// Saves 5 s after the last change, but at least once a minute while changes keep coming (`SaveDebounce`): one
    /// task sleeps until the deadline, which later changes move.
    private func scheduleCacheSave() {
        guard cacheOrigin != nil else { return }
        cacheDebounce.changed(at: nowSec)
        guard cacheSave == nil else { return }
        cacheSave = Task { [weak self] in
            while true {
                guard !Task.isCancelled, let self, let due = self.cacheDebounce.deadline else { return }
                let wait = due - self.nowSec
                if wait <= 0 { break }
                try? await Task.sleep(for: .seconds(wait))
            }
            guard !Task.isCancelled, let self else { return }
            self.cacheSave = nil
            await self.saveCacheNow()
        }
    }

    /// Takes the state on the main actor; the store encodes and writes it off it.
    private func saveCacheNow() async {
        cacheSave?.cancel()
        cacheSave = nil
        cacheDebounce.saved()
        guard let origin = cacheOrigin else { return }
        let cache = ViewCache.make(view: view, origin: origin, lastOnline: lastOnline, opened: opened, now: nowMs)
        lastOnline.merge(cache.lastOnline, uniquingKeysWith: max)
        await cacheStore.save(cache, epoch: cacheEpoch)
    }

    private func clearCache() async {
        cacheSave?.cancel()
        cacheSave = nil
        cacheDebounce.saved()
        cacheOrigin = nil
        cacheEpoch += 1
        await cacheStore.clear(epoch: cacheEpoch)
    }

    /// The web's effects: follow the pane, open what a spawn started, ask for the selected session's backlog.
    private func afterChange() {
        openPendingLink()
        if let sel = selection, sel.key != openedKey {
            openedKey = sel.key
            ViewCache.noteOpened(&opened, sel.key, now: nowMs)
            scheduleCacheSave()
        } else if selection == nil {
            openedKey = nil
        }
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
        if appActive && now.timeIntervalSince(focusSentAt) >= 25 { sendFocus() }
        afterChange()
    }

    // ── Navigation ──────────────────────────────────────────────────────────

    /// The session on screen: the top of the stack.
    var selection: Selection? {
        if case .session(let s)? = path.last { return s }
        return nil
    }

    /// The SSH terminal on screen: the top of the stack.
    var activeSsh: (producerId: String, paneId: String)? {
        if case .ssh(let pid, let paneId)? = path.last { return (pid, paneId) }
        return nil
    }

    /// The mirrored browser pane on screen: the top of the stack.
    var activeBrowser: (producerId: String, paneId: String)? {
        if case .browser(let pid, let paneId)? = path.last { return (pid, paneId) }
        return nil
    }

    func sshPane(producerId: String, paneId: String) -> SshPane? {
        view.producers[producerId]?.workspaces.lazy.flatMap(\.sshPanes).first { $0.id == paneId }
    }

    func browserPane(producerId: String, paneId: String) -> BrowserPane? {
        view.producers[producerId]?.workspaces.lazy.flatMap(\.browserPanes).first { $0.id == paneId }
    }

    func openSsh(producerId: String, paneId: String) {
        let route = Route.ssh(producerId: producerId, paneId: paneId)
        if path.last != route { path.append(route) }
        afterChange()
    }

    func openBrowser(producerId: String, paneId: String) {
        let route = Route.browser(producerId: producerId, paneId: paneId)
        if path.last != route { path.append(route) }
        afterChange()
    }

    func registerTermSink(producerId: String, paneId: String, handler: @escaping (TermChunk) -> Void) {
        termSinks["\(producerId)\n\(paneId)"] = handler
    }

    func unregisterTermSink(producerId: String, paneId: String) {
        termSinks.removeValue(forKey: "\(producerId)\n\(paneId)")
    }

    func registerBrowserSink(producerId: String, paneId: String, handler: @escaping (BrowserFrame) -> Void) {
        browserSinks["\(producerId)\n\(paneId)"] = handler
    }

    func unregisterBrowserSink(producerId: String, paneId: String) {
        browserSinks.removeValue(forKey: "\(producerId)\n\(paneId)")
    }

    func browserOpen(producerId: String, paneId: String, maxWidth: Int? = nil) {
        relay?.send(.browserOpen(producerId: producerId, paneId: paneId, maxWidth: maxWidth))
    }

    func browserClose(producerId: String, paneId: String) {
        relay?.send(.browserClose(producerId: producerId, paneId: paneId))
    }

    func browserAction(producerId: String, paneId: String, action: BrowserAction) {
        relay?.send(.browserAction(producerId: producerId, paneId: paneId, action: action))
    }

    func closeBrowserPane(producerId: String, paneId: String) {
        guard send(.close(paneId: paneId), producerId: producerId) != nil else { return }
        let route = Route.browser(producerId: producerId, paneId: paneId)
        if let i = path.lastIndex(of: route) { path.removeSubrange(i...) }
    }

    func termOpen(producerId: String, paneId: String, cols: Int?, rows: Int?) {
        relay?.send(.termOpen(producerId: producerId, paneId: paneId, cols: cols, rows: rows))
    }

    func termClose(producerId: String, paneId: String) {
        relay?.send(.termClose(producerId: producerId, paneId: paneId))
    }

    func termInput(producerId: String, paneId: String, data: Data) {
        guard !data.isEmpty else { return }
        relay?.send(.termInput(producerId: producerId, paneId: paneId, data: data))
    }

    func termResize(producerId: String, paneId: String, cols: Int, rows: Int) {
        relay?.send(.termResize(producerId: producerId, paneId: paneId, cols: cols, rows: rows))
    }

    func closeSshPane(producerId: String, paneId: String) {
        guard send(.close(paneId: paneId), producerId: producerId) != nil else { return }
        let route = Route.ssh(producerId: producerId, paneId: paneId)
        if let i = path.lastIndex(of: route) { path.removeSubrange(i...) }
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
    /// Names of Macs that currently have an online window running an older SplitGrid Lite.
    var outdatedDevices: [String] {
        var seen = Set<String>()
        var names: [String] = []
        for d in devices where d.envs.contains(where: { $0.producer.isOutdated }) {
            let name = d.deviceName.isEmpty ? "Mac" : d.deviceName
            if seen.insert(name).inserted { names.append(name) }
        }
        return names
    }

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

    /// Closes a session's pane from its chat and goes back to the screen it was opened from (the chat would only
    /// say the session is gone).
    func closePane(_ sel: Selection, paneId: String) {
        guard sendFromChat(.close(paneId: paneId), sel) != nil else { return }
        if let i = path.lastIndex(of: .session(sel)) { path.removeSubrange(i...) }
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
