import Foundation

// The phone's cache (ios/README.md, "Cache"): the relay keeps no session data, so the app keeps the windows'
// last state and the items of recently opened sessions, to show an offline Mac's last state and a chat at once.
// Pure: building, trimming, encoding and reading back. The file itself is the app's (AppModel).

public struct ViewCache: Sendable, Equatable, Codable {
    public static let version = 1
    /// Items are kept for this many of the most recently opened sessions…
    public static let maxSessions = 20
    /// …at most this many each (the last ones).
    public static let maxItems = 300
    /// The file's size limit; the oldest opened sessions' items go first.
    public static let maxBytes = 8 * 1024 * 1024
    /// A window not seen online for this long is dropped.
    public static let keepOfflineMs: Double = 7 * 24 * 3600 * 1000
    /// How many opened sessions `noteOpened` remembers (more than `maxSessions`: some have no items yet).
    public static let maxOpened = 60

    public struct Producer: Sendable, Equatable, Codable {
        public var state: ProducerState
        /// When the window was last seen online (ms since 1970).
        public var lastOnline: Double
        public init(state: ProducerState, lastOnline: Double) {
            self.state = state
            self.lastOnline = lastOnline
        }
    }

    public struct SessionItems: Sendable, Equatable, Codable {
        public var producerId: String
        public var sessionId: String
        /// When the session was last opened (ms since 1970).
        public var openedAt: Double
        public var items: [Item]
        public init(producerId: String, sessionId: String, openedAt: Double, items: [Item]) {
            self.producerId = producerId
            self.sessionId = sessionId
            self.openedAt = openedAt
            self.items = items
        }
    }

    public var v: Int
    /// The relay and account it belongs to (`uploadOriginKey`): another one's cache is never shown.
    public var origin: String
    public var savedAt: Double
    /// Sorted by producer id.
    public var producers: [Producer]
    /// Newest opened first.
    public var items: [SessionItems]

    public init(origin: String, savedAt: Double, producers: [Producer], items: [SessionItems]) {
        v = Self.version
        self.origin = origin
        self.savedAt = savedAt
        self.producers = producers
        self.items = items
    }

    /// When each window was last seen online, by producer id. Merge it into the previous stamps (`max`), so a window
    /// left out for being stale keeps its old stamp and stays out.
    public var lastOnline: [String: Double] {
        Dictionary(producers.map { ($0.state.producerId, $0.lastOnline) }, uniquingKeysWith: max)
    }

    /// When each cached session was last opened, by `itemKey`.
    public var opened: [String: Double] {
        Dictionary(items.map { (itemKey($0.producerId, $0.sessionId), $0.openedAt) }, uniquingKeysWith: max)
    }

    /// The cache of `view`. `lastOnline`: from the previous cache (a window online now, while connected, is stamped
    /// `now`; one without a stamp too); `opened`:
    /// when sessions were opened, by `itemKey`. Windows offline for over 7 days are left out, and items are kept only
    /// for the 20 most recently opened sessions their window still lists, the last 300 each.
    public static func make(view: ViewState, origin: String, lastOnline: [String: Double], opened: [String: Double], now: Double) -> ViewCache {
        var producers: [Producer] = []
        for p in view.producers.values.sorted(by: { $0.producerId < $1.producerId }) {
            // While the socket is down `online` is the last word from the relay, not news.
            let seen = p.online && view.status == .open ? now : lastOnline[p.producerId] ?? now
            guard now - seen <= keepOfflineMs else { continue }
            producers.append(Producer(state: p, lastOnline: seen))
        }
        let kept = Dictionary(producers.map { ($0.state.producerId, Set($0.state.sessions.map(\.id))) }, uniquingKeysWith: { a, _ in a })
        var items: [SessionItems] = []
        for (k, at) in opened.sorted(by: { $0.value != $1.value ? $0.value > $1.value : $0.key < $1.key }) {
            guard items.count < maxSessions else { break }
            let parts = k.split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            guard parts.count == 2, kept[parts[0]]?.contains(parts[1]) == true, let list = view.items[k], !list.isEmpty else { continue }
            items.append(SessionItems(producerId: parts[0], sessionId: parts[1], openedAt: at, items: Array(list.suffix(maxItems))))
        }
        return ViewCache(origin: origin, savedAt: now, producers: producers, items: items)
    }

    /// The JSON to write, at most `maxBytes`: the oldest opened sessions' items are dropped until it fits. Nil when it
    /// can't be encoded or the windows alone don't fit.
    public func encoded(maxBytes: Int = maxBytes) -> Data? {
        let enc = JSONEncoder()
        var c = self
        c.items = []
        guard let base = try? enc.encode(c) else { return nil }
        // Each entry adds its JSON and a comma.
        var sizes: [Int] = []
        for e in items {
            guard let d = try? enc.encode(e) else { return nil }
            sizes.append(d.count + 1)
        }
        var n = items.count
        var total = base.count + sizes.reduce(0, +)
        while n > 0 && total > maxBytes {
            n -= 1
            total -= sizes[n]
        }
        c.items = Array(items.prefix(n))
        guard let data = try? enc.encode(c), data.count <= maxBytes else { return nil }
        return data
    }

    /// A cache read back, if it is this version's and `origin`'s; windows not seen online for 7 days are dropped with
    /// their items.
    public static func decode(_ data: Data, origin: String, now: Double) -> ViewCache? {
        guard var c = try? JSONDecoder().decode(ViewCache.self, from: data), c.v == version, c.origin == origin else { return nil }
        c.producers.removeAll { now - $0.lastOnline > keepOfflineMs }
        let pids = Set(c.producers.map(\.state.producerId))
        c.items.removeAll { !pids.contains($0.producerId) }
        return c
    }

    /// Notes that a session was opened now, keeping the newest `maxOpened`.
    public static func noteOpened(_ opened: inout [String: Double], _ key: String, now: Double) {
        opened[key] = now
        guard opened.count > maxOpened else { return }
        let keep = opened.sorted { $0.value > $1.value }.prefix(maxOpened)
        opened = Dictionary(keep.map { ($0.key, $0.value) }, uniquingKeysWith: max)
    }
}

/// When to save the cache: `quiet` after the last change, but no later than `maxWait` after the first unsaved one, so
/// a stream of changes (agents at work) writes the file about once a minute, not on every frame. Times in seconds.
public struct SaveDebounce: Sendable, Equatable {
    public var quiet: Double
    public var maxWait: Double
    public private(set) var firstChange: Double?
    public private(set) var lastChange: Double?

    public init(quiet: Double = 5, maxWait: Double = 60) {
        self.quiet = quiet
        self.maxWait = maxWait
    }

    /// Notes a change.
    public mutating func changed(at t: Double) {
        if firstChange == nil { firstChange = t }
        lastChange = t
    }

    /// When the pending changes are due to be saved; nil: nothing pending.
    public var deadline: Double? {
        guard let first = firstChange, let last = lastChange else { return nil }
        return min(last + quiet, first + maxWait)
    }

    /// The changes so far were saved.
    public mutating func saved() {
        firstChange = nil
        lastChange = nil
    }
}
