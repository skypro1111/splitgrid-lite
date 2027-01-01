import Foundation

/// A session on the home screen's "Recent" list, with where it lives.
public struct RecentSession: Sendable, Equatable, Identifiable {
    public var producerId: String
    public var session: Session
    /// The window's name.
    public var envName: String
    /// The workspace's name; nil when its pane is not in the window's tree.
    public var workspaceName: String?
    public var online: Bool
    public var id: String { itemKey(producerId, session.id) }
}

/// The sessions that have had a prompt or a reply, across every window, the latest activity first: top-level sessions
/// (subagents are reached from their parent) other than "ready" ones, which have not had a turn yet. Ties are broken
/// by the producer and session ids, so the order never depends on the dictionary's.
public func recentSessions(_ producers: [String: ProducerState], limit: Int = 15) -> [RecentSession] {
    var out: [RecentSession] = []
    for p in producers.values {
        let ids = Set(p.sessions.map(\.id))
        for s in p.sessions where s.state != "ready" {
            if let parent = s.parentId, parent != s.id, ids.contains(parent) { continue }
            let ws = p.workspaces.first { $0.id == s.workspaceId }
            out.append(RecentSession(producerId: p.producerId, session: s, envName: p.envName, workspaceName: ws?.name, online: p.online))
        }
    }
    out.sort { a, b in
        if a.session.updatedAt != b.session.updatedAt { return a.session.updatedAt > b.session.updatedAt }
        return a.id < b.id
    }
    return Array(out.prefix(limit))
}

/// A workspace on the home screen's "Recent" list, ordered by latest activity.
public struct RecentWorkspace: Sendable, Equatable, Identifiable {
    public var producerId: String
    public var workspaceId: String
    public var name: String
    public var cwd: String?
    public var envName: String
    public var deviceName: String
    public var active: Bool
    public var online: Bool
    public var sessionCount: Int
    public var waiting: Int
    public var sshCount: Int
    public var browserCount: Int
    /// Latest `updatedAt` among top-level non-ready sessions in this workspace; nil if none yet.
    public var updatedAt: Double?
    public var id: String { itemKey(producerId, workspaceId) }

    public init(
        producerId: String, workspaceId: String, name: String, cwd: String? = nil, envName: String,
        deviceName: String, active: Bool = false, online: Bool = true, sessionCount: Int = 0,
        waiting: Int = 0, sshCount: Int = 0, browserCount: Int = 0, updatedAt: Double? = nil
    ) {
        self.producerId = producerId
        self.workspaceId = workspaceId
        self.name = name
        self.cwd = cwd
        self.envName = envName
        self.deviceName = deviceName
        self.active = active
        self.online = online
        self.sessionCount = sessionCount
        self.waiting = waiting
        self.sshCount = sshCount
        self.browserCount = browserCount
        self.updatedAt = updatedAt
    }
}

/// Active or recently used workspaces across every window, latest activity first.
/// Includes workspaces that have sessions, open browsers or SSH panes, or are currently active in their window.
public func recentWorkspaces(_ producers: [String: ProducerState], limit: Int = 20) -> [RecentWorkspace] {
    var out: [RecentWorkspace] = []
    for p in producers.values {
        let ids = Set(p.sessions.map(\.id))
        var topByWs: [String: [Session]] = [:]
        for s in p.sessions {
            if let parent = s.parentId, parent != s.id, ids.contains(parent) { continue }
            topByWs[s.workspaceId, default: []].append(s)
        }
        for w in p.workspaces {
            let sessions = topByWs[w.id] ?? []
            let latest = sessions.filter { $0.state != "ready" }.map(\.updatedAt).max()
            let sshCount = w.sshPanes.count
            let browserCount = w.browserPanes.count
            if sessions.isEmpty && sshCount == 0 && browserCount == 0 && !w.active { continue }
            out.append(
                RecentWorkspace(
                    producerId: p.producerId,
                    workspaceId: w.id,
                    name: w.name,
                    cwd: w.cwd,
                    envName: p.envName,
                    deviceName: p.deviceName,
                    active: w.active,
                    online: p.online,
                    sessionCount: sessions.count,
                    waiting: sessions.filter { $0.state == "waiting" }.count,
                    sshCount: sshCount,
                    browserCount: browserCount,
                    updatedAt: latest
                ))
        }
    }
    out.sort { a, b in
        switch (a.updatedAt, b.updatedAt) {
        case (let ta?, let tb?) where ta != tb: return ta > tb
        case (.some, .none): return true
        case (.none, .some): return false
        default: break
        }
        if a.online != b.online { return a.online }
        if a.active != b.active { return a.active }
        let aPanes = a.browserCount + a.sshCount + a.sessionCount
        let bPanes = b.browserCount + b.sshCount + b.sessionCount
        if aPanes != bPanes { return aPanes > bPanes }
        return a.id < b.id
    }
    return Array(out.prefix(limit))
}
