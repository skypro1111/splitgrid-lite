import Foundation

/// Merges `incoming` into `existing` (remote/lib/items.ts): items upsert by `id` (a re-sent item replaces the old copy
/// in its old place), the result is ordered by `seq` (stable for equal seq), and past `cap` the lowest-`seq` items
/// are dropped.
public func mergeItems(_ existing: [Item], _ incoming: [Item], cap: Int) -> [Item] {
    var order: [String] = []
    var byId: [String: Item] = [:]
    for it in existing + incoming {
        if byId[it.id] == nil { order.append(it.id) }
        byId[it.id] = it
    }
    var indexed: [(i: Int, item: Item)] = []
    for (i, id) in order.enumerated() { indexed.append((i, byId[id]!)) }
    indexed.sort { a, b in a.item.seq != b.item.seq ? a.item.seq < b.item.seq : a.i < b.i }
    let out: [Item] = indexed.map { $0.item }
    return out.count > cap ? Array(out.suffix(cap)) : out
}

/// Items the relay keeps per session.
public let backlogCap = 500
