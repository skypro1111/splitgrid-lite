import Foundation

// The composer's slash-command menu (PROTOCOL.md `commands`): what is typed, what matches, what a pick fills in.
// A port of remote/lib/slash.ts.

/// The text after a leading `/` while the command name is still being typed (no whitespace yet), else nil.
public func slashQuery(_ draft: String) -> String? {
    guard draft.hasPrefix("/") else { return nil }
    let q = draft.dropFirst()
    return q.contains(where: \.isWhitespace) ? nil : String(q)
}

/// Commands whose name contains `query` (case-insensitive): prefix matches first, each group in list order.
public func filterCommands(_ list: [SlashCommand], _ query: String) -> [SlashCommand] {
    let q = query.lowercased()
    if q.isEmpty { return list }
    var prefix: [SlashCommand] = []
    var inner: [SlashCommand] = []
    for c in list {
        let n = c.name.lowercased()
        if n.hasPrefix(q) { prefix.append(c) } else if n.contains(q) { inner.append(c) }
    }
    return prefix + inner
}

/// The draft after picking `c`: `/name` replaces the typed name (or goes in front of a draft without one), with a
/// trailing space when the command takes arguments.
public func pickCommand(_ draft: String, _ c: SlashCommand) -> String {
    let takesArgs = c.args != nil && c.args != ""
    let head = "/\(c.name)\(takesArgs ? " " : "")"
    if !draft.hasPrefix("/") {
        let trimmed = jsTrim(draft)
        return trimmed.isEmpty ? head : "\(head)\(takesArgs ? "" : " ")\(String(draft.drop(while: \.isWhitespace)))"
    }
    let rest = draft.dropFirst().drop(while: { !$0.isWhitespace }).drop(while: \.isWhitespace)
    return rest.isEmpty ? head : "/\(c.name) \(rest)"
}

/// Short label of a command's source.
public func sourceLabel(_ s: String) -> String { s.isEmpty ? "other" : String(s.prefix(12)) }

// ── /resume: the second-level list of earlier sessions (PROTOCOL.md `resumable`) ──

/// The built-in that opens an earlier session; offered even when an older producer's list lacks it.
public let resumeCommand = SlashCommand(
    name: "resume", description: "Resume an earlier session of this project", source: "builtin", args: "[session]")

/// `commands`, with `/resume` added (in name order) when there is a resumable list and the commands lack it.
public func withResume(_ commands: [SlashCommand], _ resumable: [Resumable]?) -> [SlashCommand] {
    guard resumable != nil, !commands.contains(where: { $0.name == resumeCommand.name }) else { return commands }
    var out = commands
    // JS compares strings by UTF-16 code units.
    if let i = commands.firstIndex(where: { utf16Less(resumeCommand.name, $0.name) }) {
        out.insert(resumeCommand, at: i)
    } else {
        out.append(resumeCommand)
    }
    return out
}

func utf16Less(_ a: String, _ b: String) -> Bool { a.utf16.lexicographicallyPrecedes(b.utf16) }

/// The filter typed after `/resume ` (trimmed; "" right after the space), else nil.
public func resumeQuery(_ draft: String) -> String? {
    guard draft.hasPrefix("/resume") else { return nil }
    let rest = draft.dropFirst("/resume".count)
    guard let first = rest.first, first.isWhitespace else { return nil }
    return jsTrim(String(rest.dropFirst()))
}

/// Entries whose title contains `query` (case-insensitive), or whose id starts with it (a pasted id); list order.
public func filterResumable(_ list: [Resumable], _ query: String) -> [Resumable] {
    let q = query.lowercased()
    if q.isEmpty { return list }
    return list.filter { $0.title.lowercased().contains(q) || $0.id.lowercased().hasPrefix(q) }
}

/// The prompt that opens `r`.
public func resumePrompt(_ r: Resumable) -> String { "/resume \(r.id)" }

// ── /model: the second-level list of models (PROTOCOL.md `commands`) ──

/// Claude Code's `/model`; offered for Claude Code sessions even when an older producer's list lacks it.
public let modelCommand = SlashCommand(
    name: "model", description: "Switch the model (also the default for new sessions)", source: "builtin",
    args: "[default|opus|fable|sonnet|haiku]")

/// `commands`, with `/model` added (in name order) for a Claude Code session whose commands lack it.
public func withModel(_ commands: [SlashCommand], agent: String) -> [SlashCommand] {
    guard agent == "claude", !commands.isEmpty, !commands.contains(where: { $0.name == modelCommand.name }) else { return commands }
    var out = commands
    if let i = commands.firstIndex(where: { utf16Less(modelCommand.name, $0.name) }) {
        out.insert(modelCommand, at: i)
    } else {
        out.append(modelCommand)
    }
    return out
}

/// The names a `/model` command offers: its argument hint `[a|b|c]` split, else the built-in list.
public func modelChoices(_ c: SlashCommand?) -> [String] {
    let hint = jsTrim(c?.args ?? "")
    let inner = hint.hasPrefix("[") && hint.hasSuffix("]") ? String(hint.dropFirst().dropLast()) : ""
    let names = inner.split(separator: "|").map { jsTrim(String($0)) }.filter { !$0.isEmpty && !$0.contains(where: \.isWhitespace) }
    return names.isEmpty ? modelChoices(modelCommand) : names
}

/// The filter typed after `/model ` (trimmed; "" right after the space), else nil.
public func modelQuery(_ draft: String) -> String? {
    guard draft.hasPrefix("/model") else { return nil }
    let rest = draft.dropFirst("/model".count)
    guard let first = rest.first, first.isWhitespace else { return nil }
    return jsTrim(String(rest.dropFirst()))
}

/// Choices starting with `query` (case-insensitive), list order.
public func filterModels(_ list: [String], _ query: String) -> [String] {
    let q = query.lowercased()
    return q.isEmpty ? list : list.filter { $0.lowercased().hasPrefix(q) }
}

/// Whether `choice` names the model a session reports ("opus" for "Opus 5.5"); "default" never does.
public func modelMatches(_ choice: String, current: String?) -> Bool {
    guard let current, choice != "default" else { return false }
    return current.lowercased().split(separator: " ").first.map(String.init) == choice.lowercased()
}

/// "just now", "5 min ago", "3 h ago" (today), "yesterday", "4 days ago", then "Mar 5" / "Mar 5, 2024". Local time.
public func relativeTime(_ ts: Double, now: Double, calendar: Calendar = .current) -> String {
    let diff = now - ts
    if diff < 60_000 { return "just now" }
    if diff < 3_600_000 { return "\(Int(diff / 60_000)) min ago" }
    let a = calendar.startOfDay(for: Date(timeIntervalSince1970: ts / 1000))
    let b = calendar.startOfDay(for: Date(timeIntervalSince1970: now / 1000))
    let days = calendar.dateComponents([.day], from: a, to: b).day ?? 0
    if days <= 0 { return "\(Int(diff / 3_600_000)) h ago" }
    if days == 1 { return "yesterday" }
    if days < 7 { return "\(days) days ago" }
    let d = Date(timeIntervalSince1970: ts / 1000)
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US")
    f.calendar = calendar
    f.timeZone = calendar.timeZone
    let sameYear = calendar.component(.year, from: d) == calendar.component(.year, from: Date(timeIntervalSince1970: now / 1000))
    f.dateFormat = sameYear ? "MMM d" : "MMM d, yyyy"
    return f.string(from: d)
}

/// The tree's short age: "now", "5m", "3h", "2d".
public func shortAge(_ ms: Double, now: Double) -> String {
    let d = max(0, Int(((now - ms) / 1000).rounded()))
    if d < 45 { return "now" }
    if d < 3600 { return "\(Int((Double(d) / 60).rounded()))m" }
    if d < 86400 { return "\(Int((Double(d) / 3600).rounded()))h" }
    return "\(Int((Double(d) / 86400).rounded()))d"
}

private let agentNames = ["claude": "Claude Code", "antigravity": "Antigravity", "codex": "Codex"]

/// "Claude Code", "Antigravity", "Codex", else the agent capitalized.
public func agentLabel(_ a: String) -> String {
    if let n = agentNames[a] { return n }
    return a.isEmpty ? "Agent" : a.prefix(1).uppercased() + a.dropFirst()
}

// ── New agent: one entry per agent ──

/// The command an agent is started with unless Settings name another.
public func defaultCommand(_ agent: String) -> String { agent == "antigravity" ? "agy" : agent }

/// The window's launchers as the app offers them: one per agent (Claude Code, Antigravity, Codex, then others in
/// the window's order), started with `chosen[agent]` when the window has that command (for this agent or for none
/// it knows), else the agent's own command ([`defaultCommand`]), else its first wrapper; then the other launchers of
/// no known agent, as they are.
public func agentLaunchers(_ launchers: [Launcher], chosen: [String: String]) -> [Launcher] {
    var groups: [String: [Launcher]] = [:]
    var order: [String] = []
    for l in launchers {
        guard let a = l.agent else { continue }
        if groups[a] == nil { order.append(a) }
        groups[a, default: []].append(l)
    }
    let known = ["claude", "antigravity", "codex"]
    order = known.filter { groups[$0] != nil } + order.filter { !known.contains($0) }
    var rest = launchers.filter { $0.agent == nil }
    let picked: [Launcher] = order.compactMap { a in
        let g = groups[a] ?? []
        if let own = g.first(where: { $0.cmd == chosen[a] }) { return own }
        if let i = rest.firstIndex(where: { $0.cmd == chosen[a] }) { return Launcher(cmd: rest.remove(at: i).cmd, agent: a) }
        return g.first { $0.cmd == defaultCommand(a) } ?? g.first
    }
    return picked + rest
}

/// The commands typed in Settings as they are saved: trimmed; an empty one, or the agent's own command, is not set.
public func cleanAgentCommands(_ typed: [String: String]) -> [String: String] {
    typed.reduce(into: [:]) { out, e in
        let cmd = e.value.trimmingCharacters(in: .whitespacesAndNewlines)
        if !cmd.isEmpty, cmd != defaultCommand(e.key) { out[e.key] = cmd }
    }
}

/// Whether any of `launchers` can start `agent` with `cmd`: a window types only the commands it offers.
public func offersCommand(_ launchers: [Launcher], agent: String, cmd: String) -> Bool {
    launchers.contains { $0.cmd == cmd && ($0.agent == nil || $0.agent == agent) }
}

/// The agents Settings has a command field for: the known ones, then any other in `launchers` by name.
public func commandAgents(_ launchers: [Launcher]) -> [String] {
    let known = ["claude", "antigravity", "codex"]
    return known + Set(launchers.compactMap(\.agent)).subtracting(known).sorted()
}
