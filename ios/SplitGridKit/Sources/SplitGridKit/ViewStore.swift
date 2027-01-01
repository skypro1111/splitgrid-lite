import Foundation

// The viewer's state: a pure reducer over relay → viewer messages (PROTOCOL.md "Viewer ↔ relay"), and the tree
// grouping device → env → workspace → pane → sessions. A port of remote/lib/viewstore.ts.

public enum ConnStatus: String, Sendable, Equatable {
    case connecting, open, reconnecting, signedOut
}

public struct CmdState: Sendable, Equatable {
    public enum Phase: String, Sendable, Equatable { case pending, ok, error }
    public var state: Phase
    public var error: String?
    /// What the window sent back with the result (`listDir`'s listing, `wsCreate`'s new workspace id).
    public var data: CmdData?
    public var action: CmdAction
    public var at: Double

    public init(state: Phase, error: String? = nil, data: CmdData? = nil, action: CmdAction, at: Double) {
        self.state = state
        self.error = error
        self.data = data
        self.action = action
        self.at = at
    }
}

public func itemKey(_ producerId: String, _ sessionId: String) -> String { "\(producerId)\n\(sessionId)" }

public struct ViewState: Sendable, Equatable {
    public var status: ConnStatus = .connecting
    public var producers: [String: ProducerState] = [:]
    /// Items per `itemKey`.
    public var items: [String: [Item]] = [:]
    /// Keys whose backlog arrived since the last (re)connect; only these take `items` deltas.
    public var loaded: Set<String> = []
    public var cmds: [String: CmdState] = [:]
    /// Counts the times cached backlogs were invalidated (a reconnect, a snapshot, a window starting afresh), so the
    /// UI knows to ask for a backlog again (`open`).
    public var resets = 0
    /// Counts the socket's opens: a command sent before the last one never gets its result.
    public var opens = 0
    /// Windows whose state is being synced (PROTOCOL.md): from a `snapshot` that listed the window without its state,
    /// or a fresh `hello`, until its `fwd synced`. `synced` drops the cached sessions (and commands) the window did not
    /// send since. A window not here is not syncing.
    public var syncing: [String: SyncProgress] = [:]

    public init() {}
}

/// What a syncing window sent since its snapshot or fresh hello.
public struct SyncProgress: Sendable, Equatable {
    /// A full answer starts with the tree: a `synced` before one ends an answer that began before we joined (another
    /// viewer's sync), which says nothing about what the window still has.
    public var tree = false
    public var sessions: Set<String> = []
    /// Sessions with a commands frame (a full answer sends every non-empty one).
    public var commands: Set<String> = []
    /// A `synced` came without a tree before it. Lite sends no tree before it has one, so the next `synced` prunes
    /// even without one: the answer it ends began after that first `synced`, so after we joined.
    public var ended = false
    public init() {}
}

public enum ViewAction: Sendable, Equatable {
    case msg(ToViewer)
    case status(ConnStatus)
    case cmdSent(id: String, action: CmdAction, at: Double)
    /// The phone's cache, at launch before connecting: every window offline with its last state, items not loaded.
    case restore(ViewCache)
}

/// Command results older than this are forgotten (keeps a long-running app's state small).
let cmdKeepMs: Double = 10 * 60_000

public func viewReducer(_ s: ViewState, _ a: ViewAction) -> ViewState {
    var s = s
    switch a {
    case .status(let st):
        s.status = st
        if st == .open { s.opens += 1 }
        if st != .open {
            s.loaded = []
            s.resets += 1
        }
        return s
    case .cmdSent(let id, let action, let at):
        s.cmds = s.cmds.filter { $0.value.state == .pending || at - $0.value.at < cmdKeepMs }
        s.cmds[id] = CmdState(state: .pending, action: action, at: at)
        return s
    case .restore(let cache):
        for c in cache.producers where s.producers[c.state.producerId] == nil {
            var p = c.state
            p.online = false
            s.producers[p.producerId] = p
        }
        for e in cache.items where s.items[itemKey(e.producerId, e.sessionId)] == nil && s.producers[e.producerId] != nil {
            s.items[itemKey(e.producerId, e.sessionId)] = e.items
        }
        return s
    case .msg(let m):
        switch m {
        case .snapshot(let list):
            // The relay lists only online windows, without their state (PROTOCOL.md): a window we know keeps its
            // cached tree and sessions on screen until its `fwd synced`. One listed with state (an older relay)
            // replaces ours as before. Windows not listed stay, offline, with their last state.
            var producers: [String: ProducerState] = [:]
            var syncing: [String: SyncProgress] = [:]
            for p in list {
                var np = p
                if p.workspaces.isEmpty && p.sessions.isEmpty {
                    if let prev = s.producers[p.producerId] {
                        np.workspaces = prev.workspaces
                        np.sessions = prev.sessions
                        np.commands = p.commands ?? prev.commands
                        np.resumable = p.resumable ?? prev.resumable
                    }
                    syncing[p.producerId] = SyncProgress()
                }
                producers[p.producerId] = np
            }
            for (pid, prev) in s.producers where producers[pid] == nil {
                var p = prev
                p.online = false
                producers[pid] = p
            }
            s.producers = producers
            s.syncing = syncing
            // Cached items stay on screen until the fresh backlog replaces them.
            s.loaded = []
            s.resets += 1
            return s
        case .backlog(let pid, let sid, let items, let append):
            let k = itemKey(pid, sid)
            let prev = append ? (s.items[k] ?? []) : []
            s.items[k] = mergeItems(prev, items, cap: backlogCap)
            s.loaded.insert(k)
            return s
        case .termData:
            // Raw SSH VT bytes go directly to the open terminal view, not into ViewState.
            return s
        case .browserFrame:
            // Mirrored browser frames go directly to the open BrowserMirrorView, not into ViewState.
            return s
        case .mutes:
            // Mute sync frames live in AppSettings and are applied directly by AppModel.
            return s
        case .offline(let pid):
            s.producers[pid]?.online = false
            s.syncing[pid] = nil
            return s
        case .removed(let pid):
            // Only an older relay sends it.
            s.producers[pid] = nil
            s.syncing[pid] = nil
            let pre = "\(pid)\n"
            s.items = s.items.filter { !$0.key.hasPrefix(pre) }
            s.loaded = s.loaded.filter { !$0.hasPrefix(pre) }
            return s
        case .cmdResult(let id, let ok, let error, let data):
            guard var c = s.cmds[id] else { return s }
            c.state = ok ? .ok : .error
            c.error = error
            if let data { c.data = data }
            s.cmds[id] = c
            return s
        case .fwd(let pid, let msg):
            return applyFwd(s, pid, msg)
        }
    }
}

private func applyFwd(_ s: ViewState, _ pid: String, _ msg: FwdMsg) -> ViewState {
    var s = s
    switch msg {
    case .hello(let h):
        let prev = s.producers[pid]
        let fresh = prev == nil || prev?.online == false
        // A hello from a (re)connected window starts it afresh: its full state follows (the relay asks it to sync),
        // ending with `synced`. Until then its last state stays on screen, as after a snapshot, so an open chat of it
        // doesn't go "gone" for a moment; `synced` then drops the sessions it no longer has. A repeated hello of an
        // online window (names, launchers, flags changed) keeps everything.
        var p = ProducerState(
            producerId: pid, deviceId: h.deviceId, deviceName: h.deviceName, envId: h.envId, envName: h.envName, online: true,
            control: h.control, workspaces: prev?.workspaces ?? [], sessions: prev?.sessions ?? [], ssh: h.ssh,
            browser: h.browser, v: h.v ?? (fresh ? nil : prev?.v))
        p.launchers = h.launchers
        p.sshConnections = h.sshConnections
        p.files = h.files
        p.uploads = h.uploads
        p.commands = prev?.commands
        p.resumable = prev?.resumable
        s.producers[pid] = p
        if fresh {
            let pre = "\(pid)\n"
            s.loaded = s.loaded.filter { !$0.hasPrefix(pre) }
            s.resets += 1
            s.syncing[pid] = SyncProgress()
        }
        return s
    case .synced:
        guard var seen = s.syncing[pid] else { return s }
        guard seen.tree || seen.ended else {
            seen.ended = true
            s.syncing[pid] = seen
            return s
        }
        s.syncing[pid] = nil
        guard var p = s.producers[pid] else { return s }
        let kept = Set(p.sessions.map(\.id)).intersection(seen.sessions)
        p.commands = p.commands?.filter { kept.contains($0.key) && seen.commands.contains($0.key) }
        p.resumable = p.resumable?.filter { kept.contains($0.key) && seen.commands.contains($0.key) }
        s.producers[pid] = p
        let ids = Set(p.sessions.map(\.id)).subtracting(seen.sessions)
        return ids.isEmpty ? s : dropSessions(s, pid, ids)
    case .tree(let ws):
        s.producers[pid]?.workspaces = ws
        s.syncing[pid]?.tree = true
        return s
    case .control(let on):
        s.producers[pid]?.control = on
        return s
    case .session(let sess):
        guard var p = s.producers[pid] else { return s }
        if let i = p.sessions.firstIndex(where: { $0.id == sess.id }) {
            p.sessions[i] = sess
        } else {
            p.sessions.insert(sess, at: 0)
        }
        s.producers[pid] = p
        s.syncing[pid]?.sessions.insert(sess.id)
        return s
    case .gone(let sid):
        // The relay also sends a `gone` for each of a parent's subagent sessions; drop them here too, just in case.
        var ids: Set<String> = [sid]
        for x in s.producers[pid]?.sessions ?? [] where x.parentId == sid { ids.insert(x.id) }
        return dropSessions(s, pid, ids)
    case .commands(let sid, let commands, let resumable):
        guard var p = s.producers[pid] else { return s }
        if let resumable {
            var r = p.resumable ?? [:]
            r[sid] = resumable
            p.resumable = r
        } else {
            p.resumable = dropIds(p.resumable, [sid])
        }
        var c = p.commands ?? [:]
        c[sid] = commands
        p.commands = c
        s.producers[pid] = p
        s.syncing[pid]?.commands.insert(sid)
        return s
    case .items(let sid, let reset, let items):
        let k = itemKey(pid, sid)
        // A reset replaces whatever we had; a delta only applies on top of a loaded backlog.
        if reset {
            s.items[k] = mergeItems([], items, cap: backlogCap)
            s.loaded.insert(k)
            return s
        }
        guard s.loaded.contains(k) else { return s }
        s.items[k] = mergeItems(s.items[k] ?? [], items, cap: backlogCap)
        return s
    }
}

/// Drops sessions of a window with their subagent sessions, commands, resumable lists and items.
private func dropSessions(_ s: ViewState, _ pid: String, _ ids: Set<String>) -> ViewState {
    var s = s
    var ids = ids
    for x in s.producers[pid]?.sessions ?? [] where x.parentId.map(ids.contains) == true { ids.insert(x.id) }
    if var p = s.producers[pid] {
        p.sessions.removeAll { ids.contains($0.id) }
        p.commands = dropIds(p.commands, ids)
        p.resumable = dropIds(p.resumable, ids)
        s.producers[pid] = p
    }
    s.syncing[pid]?.sessions.subtract(ids)
    let keys = Set(ids.map { itemKey(pid, $0) })
    s.items = s.items.filter { !keys.contains($0.key) }
    s.loaded.subtract(keys)
    return s
}

/// The notification a relay message means, judged on the state before it is applied (`sessionAlert`): none for a
/// session a window re-sends while it syncs (its cached copy may be hours old, so "finished" would be stale news),
/// nor for one restored from the cache and not yet synced.
public func viewAlert(before s: ViewState, _ m: ToViewer) -> (selection: Selection, session: Session, alert: SessionAlert)? {
    guard case .fwd(let pid, .session(let next)) = m else { return nil }
    guard s.syncing[pid] == nil || s.syncing[pid]!.sessions.contains(next.id) else { return nil }
    let previous = s.producers[pid]?.sessions.first { $0.id == next.id }
    guard let alert = sessionAlert(previous: previous, next: next) else { return nil }
    return (Selection(producerId: pid, sessionId: next.id), next, alert)
}

private func dropIds<T>(_ rec: [String: T]?, _ ids: Set<String>) -> [String: T]? {
    guard let rec, ids.contains(where: { rec[$0] != nil }) else { return rec }
    return rec.filter { !ids.contains($0.key) }
}

// ── tree grouping (device → env → workspace → pane → sessions) ───────────────

public struct PaneNode: Sendable, Equatable, Identifiable {
    public var id: String
    public var title: String
    /// Newest first; subagent sessions are not here but in `subs`.
    public var sessions: [Session]
    /// Subagent sessions by their parent's id: running ones first, then newest first.
    public var subs: [String: [Session]]
    public var waiting: Int
}

public struct WorkspaceNode: Sendable, Equatable, Identifiable {
    public static let otherId = "\u{0}other"
    public var id: String
    public var name: String
    /// The workspace's folder, as the window sent it.
    public var cwd: String?
    /// The one the window shows.
    public var active: Bool
    /// Empty for a workspace of the window without agent sessions.
    public var panes: [PaneNode]
    /// SSH terminal panes in this workspace.
    public var sshPanes: [SshPane]
    /// Embedded browser panes in this workspace.
    public var browserPanes: [BrowserPane]
    public var waiting: Int
    /// False for the "Other" group of sessions whose pane is not in the tree.
    public var real: Bool

    /// Sessions shown as rows (subagents not counted).
    public var sessionCount: Int { panes.reduce(0) { $0 + $1.sessions.count } }
}

public struct EnvNode: Sendable, Equatable, Identifiable {
    public var producer: ProducerState
    public var workspaces: [WorkspaceNode]
    public var waiting: Int
    /// Sessions shown as rows of their own (subagent sessions not counted).
    public var sessionCount: Int
    public var id: String { producer.producerId }
}

public struct DeviceNode: Sendable, Equatable, Identifiable {
    public var deviceId: String
    public var deviceName: String
    public var envs: [EnvNode]
    public var waiting: Int
    public var online: Bool
    public var id: String { deviceId }
}

func newestFirst(_ a: Session, _ b: Session) -> Bool {
    a.startedAt != b.startedAt ? a.startedAt > b.startedAt : a.updatedAt > b.updatedAt
}

/// A stable sort (Swift's `sort` is not guaranteed stable; JS's is).
func stableSorted<T>(_ list: [T], by less: (T, T) -> Bool) -> [T] {
    list.enumerated().sorted { x, y in
        if less(x.element, y.element) { return true }
        if less(y.element, x.element) { return false }
        return x.offset < y.offset
    }.map(\.element)
}

func runningFirst(_ a: Session, _ b: Session) -> Bool {
    let ra = a.state == "working"
    let rb = b.state == "working"
    if ra != rb { return ra }
    return newestFirst(a, b)
}

/// Splits a parent's subagent sessions into the running ones (always shown) and the finished ones (folded). An
/// ended parent's transcript is no longer read, so none of its subagents counts as running.
public func splitSubs(_ subs: [Session], parent: Session? = nil) -> (running: [Session], finished: [Session]) {
    if parent?.state == "ended" { return ([], subs) }
    return (subs.filter { $0.state == "working" }, subs.filter { $0.state != "working" })
}

/// JS `localeCompare` for ordering names.
func localeLess(_ a: String, _ b: String) -> Bool { a.localizedCompare(b) == .orderedAscending }

public func buildTree(_ producers: [String: ProducerState]) -> [DeviceNode] {
    var devices: [DeviceNode] = []
    var deviceIndex: [String: Int] = [:]
    // Ties broken by producer id, so the order never depends on the dictionary's.
    let prods = producers.values.sorted { a, b in
        if a.deviceName != b.deviceName, a.deviceName.localizedCompare(b.deviceName) != .orderedSame { return localeLess(a.deviceName, b.deviceName) }
        if a.envName != b.envName, a.envName.localizedCompare(b.envName) != .orderedSame { return localeLess(a.envName, b.envName) }
        return a.producerId < b.producerId
    }
    for p in prods {
        var byId: [String: Session] = [:]
        for x in p.sessions where byId[x.id] == nil { byId[x.id] = x }
        // A subagent session hangs under its parent's row; one whose parent is not (or no longer) known is shown as
        // a row of its own, so it stays reachable.
        func isSub(_ x: Session) -> Bool {
            guard let parent = x.parentId else { return false }
            return parent != x.id && byId[parent] != nil
        }
        var subsOf: [String: [Session]] = [:]
        for x in p.sessions where isSub(x) { subsOf[x.parentId!, default: []].append(x) }
        for (k, list) in subsOf { subsOf[k] = stableSorted(list, by: runningFirst) }
        func subsFor(_ list: [Session]) -> [String: [Session]] {
            var out: [String: [Session]] = [:]
            for x in list { if let subs = subsOf[x.id] { out[x.id] = subs } }
            return out
        }
        let top = p.sessions.filter { !isSub($0) }
        var placed: Set<String> = []
        var workspaces: [WorkspaceNode] = []
        for w in p.workspaces {
            var panes: [PaneNode] = []
            for pane in w.panes {
                var sessions: [Session] = []
                for sid in pane.sessionIds {
                    if let sess = byId[sid], !isSub(sess), !placed.contains(sid) {
                        sessions.append(sess)
                        placed.insert(sid)
                    }
                }
                for sess in top where sess.paneId == pane.id && !placed.contains(sess.id) {
                    sessions.append(sess)
                    placed.insert(sess.id)
                }
                if sessions.isEmpty { continue }
                sessions = stableSorted(sessions, by: newestFirst)
                panes.append(
                    PaneNode(
                        id: pane.id, title: pane.title, sessions: sessions, subs: subsFor(sessions),
                        waiting: sessions.filter { $0.state == "waiting" }.count))
            }
            workspaces.append(
                WorkspaceNode(
                    id: w.id, name: w.name, cwd: w.cwd, active: w.active, panes: panes, sshPanes: w.sshPanes,
                    browserPanes: w.browserPanes, waiting: panes.reduce(0) { $0 + $1.waiting }, real: true))
        }
        // Sessions whose pane is not (yet) in the tree.
        let rest = stableSorted(top.filter { !placed.contains($0.id) }, by: newestFirst)
        if !rest.isEmpty {
            var order: [String] = []
            var panes: [String: PaneNode] = [:]
            for sess in rest {
                if panes[sess.paneId] == nil {
                    order.append(sess.paneId)
                    panes[sess.paneId] = PaneNode(id: sess.paneId, title: "Pane", sessions: [], subs: [:], waiting: 0)
                }
                panes[sess.paneId]!.sessions.append(sess)
                if let subs = subsOf[sess.id] { panes[sess.paneId]!.subs[sess.id] = subs }
                if sess.state == "waiting" { panes[sess.paneId]!.waiting += 1 }
            }
            let list = order.map { panes[$0]! }
            workspaces.append(
                WorkspaceNode(
                    id: WorkspaceNode.otherId, name: "Other", cwd: nil, active: false, panes: list, sshPanes: [],
                    browserPanes: [], waiting: list.reduce(0) { $0 + $1.waiting }, real: false))
        }
        let env = EnvNode(producer: p, workspaces: workspaces, waiting: workspaces.reduce(0) { $0 + $1.waiting }, sessionCount: top.count)
        if let i = deviceIndex[p.deviceId] {
            devices[i].envs.append(env)
            devices[i].waiting += env.waiting
            devices[i].online = devices[i].online || p.online
        } else {
            deviceIndex[p.deviceId] = devices.count
            devices.append(DeviceNode(deviceId: p.deviceId, deviceName: p.deviceName, envs: [env], waiting: env.waiting, online: p.online))
        }
    }
    return devices
}
