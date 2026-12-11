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
