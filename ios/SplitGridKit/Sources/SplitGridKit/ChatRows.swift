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
