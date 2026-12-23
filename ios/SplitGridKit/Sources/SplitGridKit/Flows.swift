import Foundation

// The viewer behaviour the web keeps in React effects (remote/app/components/RemoteApp.tsx, Workspaces.tsx), as pure
// state machines the app drives: following a pane to its next session, the "New agent" hint, the progress of a
// workspace command, asking for a backlog, and which session changes deserve a notification.

/// A session on screen.
public struct Selection: Sendable, Hashable, Codable {
    public var producerId: String
    public var sessionId: String
    public init(producerId: String, sessionId: String) {
        self.producerId = producerId
        self.sessionId = sessionId
    }
    public var key: String { itemKey(producerId, sessionId) }
}

// ── Following a pane (RemoteApp.tsx `paneRef`) ───────────────────────────────

/// The selected session is its pane's current one: when the pane moves on to another session (`/resume`, `/clear`,
/// the agent restarted), the selection follows it, so the chat stays on the pane.
public struct PaneFollower: Sendable, Equatable {
    struct Ref: Sendable, Equatable {
        var producerId: String
        var paneId: String
        var current: String
    }
    var ref: Ref?

    public init() {}

    /// The session to switch to, if the selected one's pane moved on. Call after every state change, and again with
    /// the new selection after following (as the web's effect runs again).
    public mutating func update(selection: Selection?, producers: [String: ProducerState]) -> Selection? {
        guard let s = selection, let p = producers[s.producerId] else { return nil }
        let panes = p.workspaces.flatMap(\.panes)
        if let f = ref, f.producerId == s.producerId, f.current == s.sessionId {
            if let next = panes.first(where: { $0.id == f.paneId })?.sessionIds.first, next != s.sessionId,
                p.sessions.contains(where: { $0.id == next })
            {
                ref = Ref(producerId: f.producerId, paneId: f.paneId, current: next)
                return Selection(producerId: s.producerId, sessionId: next)
            }
        }
        if let owner = panes.first(where: { $0.sessionIds.contains(s.sessionId) }), owner.sessionIds.first == s.sessionId {
            ref = Ref(producerId: s.producerId, paneId: owner.id, current: s.sessionId)
        } else if let f = ref, f.current == s.sessionId {
            ref = f
        } else {
            ref = nil
        }
        return nil
    }

    /// Runs `update` until the selection settles (at most a few hops); the final selection if it changed.
    public mutating func settle(selection: Selection?, producers: [String: ProducerState]) -> Selection? {
        var sel = selection
        var moved: Selection?
        for _ in 0..<8 {
            guard let next = update(selection: sel, producers: producers) else { break }
            sel = next
            moved = next
        }
        return moved
    }
}

// ── "New agent" (RemoteApp.tsx `spawns`) ────────────────────────────────────

public func spawnKey(_ producerId: String, _ workspaceId: String) -> String { "\(producerId)\n\(workspaceId)" }

/// A "New agent" sent from a workspace. `known`: the workspace's sessions at the time, so the hint ends when a new
/// one shows up there (its agent's first hook), or after `SpawnTracker.hintMs`.
public struct Spawn: Sendable, Equatable {
    public var producerId: String
    public var workspaceId: String
    public var launcher: String
    /// Nil: it could not be sent.
    public var cmdId: String?
    public var at: Double
    public var known: Set<String>
}

public enum SpawnStatus: Sendable, Equatable {
    case sending
    case starting
    case error(String?)

    public var isError: Bool { if case .error = self { true } else { false } }
}

public struct SpawnTracker: Sendable, Equatable {
    public static let hintMs: Double = 60_000
    public private(set) var spawns: [String: Spawn] = [:]

    public init() {}

    public mutating func start(producerId: String, workspaceId: String, launcher: String, cmdId: String?, at: Double, producers: [String: ProducerState]) {
        let known = Set(
            (producers[producerId]?.sessions ?? []).filter { $0.workspaceId == workspaceId && $0.parentId == nil }.map(\.id))
        spawns[spawnKey(producerId, workspaceId)] = Spawn(
            producerId: producerId, workspaceId: workspaceId, launcher: launcher, cmdId: cmdId, at: at, known: known)
    }

    public mutating func dismiss(_ key: String) { spawns[key] = nil }

    public func status(_ sp: Spawn, cmds: [String: CmdState]) -> SpawnStatus {
        guard let id = sp.cmdId else { return .error("not connected to the relay") }
        let c = cmds[id]
        if c?.state == .error { return .error(c?.error) }
        return c?.state == .ok ? .starting : .sending
    }

    public func status(forKey key: String, cmds: [String: CmdState]) -> SpawnStatus? {
        spawns[key].map { status($0, cmds: cmds) }
    }

    /// Ends the hints whose session appeared (or that timed out) and returns the sessions to open: an agent started
    /// from here opens its session once the window took the command. Errors stay until dismissed.
    public mutating func tick(now: Double, producers: [String: ProducerState], cmds: [String: CmdState]) -> (open: [Selection], nextDeadline: Double?) {
        var open: [Selection] = []
        var next: Double?
        for (k, sp) in spawns {
            let st = status(sp, cmds: cmds)
            if st.isError { continue }
            // The window's sessions list is newest first.
            let appeared = (producers[sp.producerId]?.sessions ?? []).first {
                $0.workspaceId == sp.workspaceId && $0.parentId == nil && !sp.known.contains($0.id)
            }
            if let a = appeared, st == .starting { open.append(Selection(producerId: sp.producerId, sessionId: a.id)) }
            if appeared != nil || now - sp.at >= SpawnTracker.hintMs {
                spawns[k] = nil
            } else {
                next = min(next ?? .infinity, sp.at + SpawnTracker.hintMs)
            }
        }
        return (open, next)
    }
}

// ── Workspace commands (Workspaces.tsx `useWsCmd`) ──────────────────────────

/// A command whose outcome a form follows.
public struct TrackedCmd: Sendable, Equatable {
    public static let waitMs: Double = 35_000
    /// Nil: it could not be sent.
    public var id: String?
    public var action: CmdAction
    public var at: Double
    /// `ViewState.opens` when it was sent: a command sent before the socket reopened never gets its result.
    public var opens: Int

    public init(id: String?, action: CmdAction, at: Double, opens: Int) {
        self.id = id
        self.action = action
        self.at = at
        self.opens = opens
    }

    public enum Phase: Sendable, Equatable {
        case pending
        case ok(CmdData?)
        case error(String?)
    }

    /// Pending, ok (with its data) or error. A command that could not be sent, was lost with the socket, or got no
    /// answer in time ends as an error, never a spinner.
    public func phase(in state: ViewState, now: Double) -> Phase {
        guard let id else { return .error("not connected to the relay") }
        if let c = state.cmds[id], c.state != .pending {
            return c.state == .ok ? .ok(c.data) : .error(c.error)
        }
        if state.status != .open || state.opens != opens { return .error("the connection dropped; try again") }
        if now - at >= TrackedCmd.waitMs { return .error("no answer from the window") }
        return .pending
    }
}

extension TrackedCmd.Phase {
    public var isPending: Bool { self == .pending }
    public var errorText: String? { if case .error(let e) = self { cmdErrorText(e) } else { nil } }
}

// ── Asking for a backlog ────────────────────────────────────────────────────

/// Sends `open` once per selected session and cache invalidation (RemoteApp.tsx's backlog effect).
public struct BacklogRequests: Sendable, Equatable {
    var sent: [String: Int] = [:]
    public init() {}

    /// Whether to send `open` for `selection` now; records it when so. Never for an offline window (its cached items
    /// stay on screen); a window coming back online counts a reset, so the session is asked for then.
    public mutating func shouldOpen(_ selection: Selection?, in state: ViewState) -> Bool {
        guard let s = selection, state.status == .open else { return false }
        let k = s.key
        guard !state.loaded.contains(k), let p = state.producers[s.producerId], p.online, p.sessions.contains(where: { $0.id == s.sessionId }) else {
            return false
        }
        if sent[k] == state.resets { return false }
        sent[k] = state.resets
        return true
    }
}

// ── Notifications ───────────────────────────────────────────────────────────

public enum SessionAlert: Sendable, Equatable {
    case permission(tool: String, summary: String)
    case question(String)
    case waiting
    case finished
}

/// What a `session` update means for the person, if anything worth a notification: it started waiting (for a
/// permission or an answer), or it finished. Only changes of a known session count (never a snapshot, a window
/// starting afresh or a new session), and subagent sessions never do.
public func sessionAlert(previous: Session?, next: Session) -> SessionAlert? {
    guard let prev = previous, next.parentId == nil else { return nil }
    if next.state == "waiting" {
        let newWait = prev.state != "waiting" || (prev.pending == nil && next.pending != nil) || prev.pending?.key != next.pending?.key
        guard newWait else { return nil }
        switch next.pending {
        case .permission(_, let tool, let summary, _): return .permission(tool: tool, summary: summary)
        case .question(_, let qs): return .question(qs.first?.question ?? "")
        case nil: return prev.state == "waiting" ? nil : .waiting
        }
    }
    if next.state == "done" && prev.state == "working" { return .finished }
    return nil
}
