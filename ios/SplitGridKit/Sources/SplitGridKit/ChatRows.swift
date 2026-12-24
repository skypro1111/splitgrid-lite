import Foundation

/// A row of the chat: a message, or a tool call with its result (Chat.tsx `buildRows`).
public enum ChatRow: Sendable, Equatable, Identifiable {
    case message(Item)
    case tool(call: Item?, result: Item?)

    public var id: String {
        switch self {
        case .message(let it): it.id
        case .tool(let call, let result): call?.id ?? result?.id ?? ""
        }
    }
}

/// Pairs each tool result with its call (by `callId`, first result wins); a result without a known call is a row of
/// its own.
public func chatRows(_ items: [Item]) -> [ChatRow] {
    var rows: [ChatRow] = []
    var callRow: [String: Int] = [:]
    for it in items {
        switch it.kind {
        case "tool_call":
            if let c = it.callId { callRow[c] = rows.count }
            rows.append(.tool(call: it, result: nil))
        case "tool_result":
            if let c = it.callId, let i = callRow[c], case .tool(let call, nil) = rows[i] {
                rows[i] = .tool(call: call, result: it)
            } else {
                rows.append(.tool(call: nil, result: it))
            }
        default:
            rows.append(.message(it))
        }
    }
    return rows
}

/// A stable fingerprint of what a pending asks, so a form starts over when it changes.
public func pendingSignature(_ p: Pending?) -> String {
    guard let p else { return "" }
    let enc = JSONEncoder()
    enc.outputFormatting = .sortedKeys
    return (try? enc.encode(p)).map { String(decoding: $0, as: UTF8.self) } ?? ""
}

/// A prompt sent from the chat, shown until the transcript has it: the agent writes it only once it takes it up.
public struct SentPrompt: Sendable, Equatable {
    public var text: String
    public var cmdId: String
    /// The last item's `seq` when it was sent: a user item after it is the prompt's own.
    public var afterSeq: Double

    public init(text: String, cmdId: String, afterSeq: Double) {
        self.text = text
        self.cmdId = cmdId
        self.afterSeq = afterSeq
    }

    public init(text: String, cmdId: String, items: [Item]) {
        self.init(text: text, cmdId: cmdId, afterSeq: items.map(\.seq).max() ?? -1)
    }

    /// Whether it still shows: no user item came after it, and its command did not fail.
    public func shows(items: [Item], cmd: CmdState?) -> Bool {
        if cmd?.state == .error { return false }
        return !items.contains { $0.kind == "user" && $0.seq > afterSeq }
    }
}

/// Which of a chat's rows are laid out: the last [`page`] at first, `page` more each time the person scrolls to the
/// top. It holds on to the first row shown, so rows that arrive at the end only add to it (nothing above the person
/// moves); a transcript that started over (that row gone) shows its last page again.
public struct RowWindow: Sendable, Equatable {
    public static let page = 30
    public private(set) var firstId: String?
    /// The person asked for earlier pages.
    public private(set) var expanded = false

    public init() {}

    /// The index of the first row laid out.
    public func start(in rows: [ChatRow]) -> Int {
        if let f = firstId, let i = rows.firstIndex(where: { $0.id == f }) { return i }
        return max(0, rows.count - Self.page)
    }

    public func hasEarlier(in rows: [ChatRow]) -> Bool { start(in: rows) > 0 }

    /// Holds the window where it is now (after the rows loaded or changed).
    public mutating func settle(_ rows: [ChatRow]) {
        guard !rows.isEmpty else { return }
        firstId = rows[start(in: rows)].id
    }

    /// The session's backlog arrived and replaced what was shown (cached items): unless the person paged up, show its
    /// last page, not everything after the row that was first (with many new rows that would lay out hundreds).
    public mutating func settleLoaded(_ rows: [ChatRow]) {
        if !expanded { firstId = nil }
        settle(rows)
    }

    /// A page more above; the row that was first, to keep in place.
    @discardableResult
    public mutating func showEarlier(_ rows: [ChatRow]) -> String? {
        let s = start(in: rows)
        guard s > 0 else { return nil }
        firstId = rows[max(0, s - Self.page)].id
        expanded = true
        return rows[s].id
    }
}
