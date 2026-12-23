import Foundation

// A session's subagents and background shells (Session.tasks): counts and labels. A port of remote/lib/tasks.ts.

public func isRunning(_ t: AgentTask) -> Bool { t.state == "running" }

/// Tasks still running. An ended session's transcript is no longer read, so nothing of it counts as running.
public func runningTasks(_ s: Session) -> [AgentTask] {
    if s.state == "ended" { return [] }
    return (s.tasks ?? []).filter(isRunning)
}

public struct TaskCounts: Sendable, Equatable {
    public var subagents: Int
    public var shells: Int
    public var other: Int
    public var finished: Int
    /// Marked running in a session that has ended: whether it still runs is not known.
    public var unknown: Int
    public var anyRunning: Bool { subagents + shells + other > 0 }
}

public func taskCounts(_ s: Session) -> TaskCounts {
    let running = runningTasks(s)
    let subagents = running.filter { $0.kind == "subagent" }.count
    let shells = running.filter { $0.kind == "shell" }.count
    let all = s.tasks ?? []
    let unknown = s.state == "ended" ? all.filter(isRunning).count : 0
    return TaskCounts(
        subagents: subagents, shells: shells, other: running.count - subagents - shells, finished: all.count - running.count - unknown,
        unknown: unknown)
}

func plural(_ n: Int, _ one: String, _ many: String) -> String { "\(n) \(n == 1 ? one : many)" }

/// "2 subagents · 1 shell running · 3 finished"; nil when the session has no tasks.
public func taskSummary(_ s: Session) -> String? {
    guard let tasks = s.tasks, !tasks.isEmpty else { return nil }
    let c = taskCounts(s)
    var running: [String] = []
    if c.subagents > 0 { running.append(plural(c.subagents, "subagent", "subagents")) }
    if c.shells > 0 { running.append(plural(c.shells, "shell", "shells")) }
    if c.other > 0 { running.append(plural(c.other, "task", "tasks")) }
    var parts: [String] = []
    if !running.isEmpty { parts.append("\(running.joined(separator: " · ")) running") }
    if c.unknown > 0 { parts.append("\(c.unknown) unknown") }
    if c.finished > 0 { parts.append("\(c.finished) finished") }
    return parts.isEmpty ? nil : parts.joined(separator: " · ")
}

/// What a task's state reads as; a "running" task of an ended session is no longer known.
public func taskStateLabel(_ t: AgentTask, _ s: Session) -> String {
    if isRunning(t) && s.state == "ended" { return "unknown" }
    return t.state
}

/// "45s", "3m 05s", "1h 02m": from start to end (or now while running); clamped at 0, since clocks differ.
public func elapsed(_ t: AgentTask, now: Double, sessionEnded: Bool = false) -> String? {
    guard let start = t.startedAt else { return nil }
    guard let end = t.endedAt ?? (isRunning(t) && !sessionEnded ? now : nil) else { return nil }
    let sec = max(0, Int(((end - start) / 1000).rounded(.toNearestOrAwayFromZero)))
    func pad(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
    if sec < 60 { return "\(sec)s" }
    if sec < 3600 { return "\(sec / 60)m \(pad(sec % 60))s" }
    return "\(sec / 3600)h \(pad((sec / 60) % 60))m"
}
