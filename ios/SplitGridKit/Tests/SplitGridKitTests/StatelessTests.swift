import Foundation
import Testing
@testable import SplitGridKit

/// The stateless relay (remote/PROTOCOL.md): snapshots without state, `fwd synced`, and the phone's cache.
@Suite struct StatelessReducerTests {
    /// A window as the stateless relay lists it: online, no tree, no sessions.
    func bare(_ id: String = "d:e") -> ProducerState {
        producer {
            $0.producerId = id
            $0.workspaces = []
            $0.sessions = []
            $0.uploads = true
        }
    }

    func cached() -> ViewState {
        let p = producer {
            $0.producerId = "d:f"
            $0.envName = "Cached"
            $0.commands = ["s1": [SlashCommand(name: "compact")]]
        }
        let c = ViewCache(
            origin: "o", savedAt: 0,
            producers: [.init(state: producer(), lastOnline: 0), .init(state: p, lastOnline: 0)],
            items: [.init(producerId: "d:e", sessionId: "s1", openedAt: 5, items: [item(1), item(2)])])
        return viewReducer(ViewState(), .restore(c))
    }

    @Test func restoreShowsEveryWindowOfflineWithItsItemsNotLoaded() {
        let s = cached()
        #expect(s.producers.count == 2)
        #expect(s.producers.values.allSatisfy { !$0.online })
        #expect(s.producers["d:e"]?.sessions.count == 2)
        #expect(s.items[itemKey("d:e", "s1")]?.map(\.seq) == [1, 2])
        #expect(s.loaded.isEmpty)
        #expect(s.syncing.isEmpty)
    }

    @Test func aSnapshotKeepsCachedStateUntilSyncedThenDropsWhatTheSyncDidNotSend() {
        var s = run([.snapshot([bare()])], cached())
        let p = s.producers["d:e"]!
        #expect(p.online && p.uploads)
        #expect(p.sessions.map(\.id) == ["s1", "s2"], "cached sessions stay on screen while syncing")
        #expect(p.workspaces.count == 1)
        // A window the snapshot doesn't list stays, offline, with its last state.
        #expect(s.producers["d:f"]?.online == false)
        #expect(s.producers["d:f"]?.envName == "Cached")
        #expect(s.producers["d:f"]?.commands?["s1"] != nil)
        #expect(s.syncing.keys.sorted() == ["d:e"])
        s = run(
            [
                .fwd(producerId: "d:e", msg: .tree(p.workspaces)),
                .fwd(producerId: "d:e", msg: .session(sess("s2") { $0.state = "done" })),
                .fwd(producerId: "d:e", msg: .session(sess("s9"))),
            ], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s9", "s1", "s2"])
        s = run([.fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s9", "s2"])
        #expect(s.items[itemKey("d:e", "s1")] == nil, "a dropped session's cached items go too")
        #expect(s.syncing.isEmpty)
        // A later synced (another viewer's sync) is a no-op.
        let before = s
        s = run([.fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s == before)
    }

    @Test func syncedDropsSubagentsCommandsAndResumableOfDroppedSessions() {
        var s = run([.snapshot([producer {
            $0.sessions = [sess("s1"), sess("s1/a") { $0.parentId = "s1" }, sess("s2")]
            $0.commands = ["s1": [SlashCommand(name: "a")], "s2": [SlashCommand(name: "b")]]
            $0.resumable = ["s2": [Resumable(id: "r", title: "R", updatedAt: 1)]]
        }])])
        s = run([.snapshot([bare()])], s)
        s = run(
            [
                .fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .session(sess("s2"))),
                .fwd(producerId: "d:e", msg: .session(sess("s1/a") { $0.parentId = "s1" })), .fwd(producerId: "d:e", msg: .synced),
            ], s)
        // s1 went, so its subagent goes too, though re-sent; s2 sent no commands frame: its commands are empty now.
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s2"])
        #expect(s.producers["d:e"]?.commands == [:])
        #expect(s.producers["d:e"]?.resumable == [:])
    }

    @Test func aWindowWithoutATreeIsPrunedAtItsSecondSynced() {
        var s = run([.snapshot([bare()])], cached())
        s = run([.fwd(producerId: "d:e", msg: .session(sess("s2"))), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.count == 2)
        s = run([.fwd(producerId: "d:e", msg: .session(sess("s2"))), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s2"])
        #expect(s.syncing.isEmpty)
    }

    @Test func aSyncedBeforeAnyTreeEndsSomeoneElsesSyncAndPrunesNothing() {
        var s = run([.snapshot([bare()])], cached())
        s = run([.fwd(producerId: "d:e", msg: .session(sess("s2"))), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.count == 2)
        #expect(s.syncing["d:e"] != nil, "still waiting for its own answer")
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s2"], "s2 was sent since the snapshot")
    }

    @Test func offlineWhileSyncingKeepsTheCacheAndStopsTracking() {
        var s = run([.snapshot([bare()]), .offline(producerId: "d:e")], cached())
        #expect(s.producers["d:e"]?.online == false)
        #expect(s.producers["d:e"]?.sessions.count == 2)
        #expect(s.syncing.isEmpty)
        s = run([.fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.count == 2)
    }

    @Test func aRepeatedHelloOfAnOnlineWindowKeepsItsStateAndDoesNotResync() {
        var s = run([.snapshot([bare()])], cached())
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .session(sess("s1"))), .fwd(producerId: "d:e", msg: .synced)], s)
        let resets = s.resets
        var h = hello
        h.envName = "Renamed"
        s = run([.fwd(producerId: "d:e", msg: .hello(h))], s)
        #expect(s.producers["d:e"]?.envName == "Renamed")
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s1"])
        #expect(s.syncing.isEmpty)
        #expect(s.resets == resets)
    }

    @Test func anOlderRelaysSnapshotWithStateReplacesAsBefore() {
        let s = run([.snapshot([producer { $0.sessions = [sess("x")] }])], cached())
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["x"])
        #expect(s.syncing.isEmpty)
    }

    @Test func decodesSynced() {
        #expect(ToViewer.decode(#"{"t":"fwd","producerId":"d:e","msg":{"t":"synced"}}"#) == .fwd(producerId: "d:e", msg: .synced))
        #expect(ToViewer.decode(#"{"t":"fwd","producerId":"d:e","msg":{"t":"backlog","items":[]}}"#) == nil)
    }
}

@Suite struct StatelessAlertTests {
    @Test func noAlertForASessionResentWhileItsWindowSyncs() {
        // Cached: s1 working. The Mac finished it while the phone was away: the sync's upsert is old news.
        var s = run([.snapshot([producer()])])
        s = run([.offline(producerId: "d:e")], s)
        s = run([.snapshot([producer { $0.workspaces = []; $0.sessions = [] }])], s)
        let done: ToViewer = .fwd(producerId: "d:e", msg: .session(sess("s1") { $0.state = "done" }))
        #expect(viewAlert(before: s, done) == nil)
        s = run([done], s)
        // Once sent in this sync, a change of it is news again.
        let waiting: ToViewer = .fwd(producerId: "d:e", msg: .session(sess("s1") { $0.state = "waiting" }))
        #expect(viewAlert(before: s, waiting)?.alert == .waiting)
        // And after synced, as usual.
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .synced)], s)
        let a = viewAlert(before: s, waiting)
        #expect(a?.alert == .waiting)
        #expect(a?.selection == Selection(producerId: "d:e", sessionId: "s1"))
    }

    @Test func noAlertAfterAFreshHelloUntilTheSessionIsResent() {
        var s = run([.snapshot([producer()]), .offline(producerId: "d:e"), .fwd(producerId: "d:e", msg: .hello(hello))])
        let done: ToViewer = .fwd(producerId: "d:e", msg: .session(sess("s1") { $0.state = "done" }))
        #expect(viewAlert(before: s, done) == nil)
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(viewAlert(before: s, .fwd(producerId: "d:e", msg: .tree([]))) == nil, "only session frames")
    }

    @Test func aChangeOfAKnownSessionStillAlertsWithAnOlderRelay() {
        let s = run([.snapshot([producer()])])
        let done: ToViewer = .fwd(producerId: "d:e", msg: .session(sess("s1") { $0.state = "done" }))
        #expect(viewAlert(before: s, done)?.alert == .finished)
    }
}

@Suite struct StatelessOpenTests {
    @Test func neverOpensForAnOfflineWindowAndOpensOnceItIsBack() {
        var r = BacklogRequests()
        var ask = false
        let sel = Selection(producerId: "d:e", sessionId: "s1")
        var s = viewReducer(StatelessReducerTests().cached(), .status(.open))
        ask = r.shouldOpen(sel, in: s)
        #expect(!ask, "restored windows are offline")
        s = run([.snapshot([])], s)
        ask = r.shouldOpen(sel, in: s)
        #expect(!ask, "not in the snapshot: still offline")
        #expect(s.items[sel.key]?.count == 2, "its cached items stay")
        s = run([.fwd(producerId: "d:e", msg: .hello(hello))], s)
        ask = r.shouldOpen(sel, in: s)
        #expect(ask, "back online")
        ask = r.shouldOpen(sel, in: s)
        #expect(!ask, "once")
        s = run([.offline(producerId: "d:e"), .snapshot([StatelessReducerTests().bare()])], s)
        ask = r.shouldOpen(sel, in: s)
        #expect(ask, "online in a new snapshot")
    }

    @Test func aBacklogReplacesTheCachedItems() {
        var s = run([.snapshot([StatelessReducerTests().bare()])], StatelessReducerTests().cached())
        s = run([.backlog(producerId: "d:e", sessionId: "s1", items: [item(2), item(3)], append: false)], s)
        #expect(s.items[itemKey("d:e", "s1")]?.map(\.seq) == [2, 3])
        #expect(s.loaded.contains(itemKey("d:e", "s1")))
    }
}

@Suite struct RowWindowLoadedTests {
    func rows(_ ids: Range<Int>) -> [ChatRow] { ids.map { .message(Item(id: "r\($0)", seq: Double($0), kind: "assistant", text: "t")) } }

    @Test func aBacklogReplacingCachedRowsShowsItsLastPage() {
        var w = RowWindow()
        w.settle(rows(0..<100))
        #expect(w.firstId == "r70")
        // The backlog has 200 rows after the cached ones: without re-anchoring 230 rows would be laid out.
        let fresh = rows(50..<300)
        #expect(w.start(in: fresh) == 20)
        w.settleLoaded(fresh)
        #expect(w.start(in: fresh) == fresh.count - RowWindow.page)
    }

    @Test func aPersonWhoPagedUpKeepsTheirPlace() {
        var w = RowWindow()
        let cached = rows(0..<100)
        w.settle(cached)
        w.showEarlier(cached)
        #expect(w.firstId == "r40")
        w.settleLoaded(rows(10..<150))
        #expect(w.firstId == "r40")
    }
}

@Suite struct ViewCacheTests {
    let now: Double = 10 * 24 * 3600 * 1000

    func view() -> ViewState {
        var s = run([.snapshot([producer {
            $0.launchers = [Launcher(cmd: "claude", agent: "claude")]
            $0.files = true
            $0.commands = ["s1": [SlashCommand(name: "compact", description: "Compact", source: "builtin", args: "[x]")]]
            $0.resumable = ["s1": [Resumable(id: "r1", title: "Old", updatedAt: 3, prompts: 2)]]
            $0.workspaces[0].active = true
            $0.workspaces[0].cwd = "/w"
            $0.sessions[1].pending = .permission(key: "k", tool: "Bash", summary: "ls", options: [PermissionOption(n: 1, label: "Yes")])
        }])])
        s.producers["d:old"] = producer {
            $0.producerId = "d:old"
            $0.online = false
        }
        s.producers["d:off"] = producer {
            $0.producerId = "d:off"
            $0.online = false
        }
        s.items[itemKey("d:e", "s1")] = (0..<400).map { item(Double($0)) }
        s.items[itemKey("d:e", "s2")] = [item(1)]
        s.items[itemKey("d:e", "gone")] = [item(1)]
        s.items[itemKey("d:old", "s1")] = [item(1)]
        s.items[itemKey("d:off", "s1")] = [item(1)]
        s.status = .open
        return s
    }

    @Test func keepsWindowsSeenInTheLastWeekAndTheItemsOfOpenedSessions() throws {
        let opened = [itemKey("d:e", "s1"): 9.0, itemKey("d:e", "s2"): 8, itemKey("d:e", "gone"): 7, itemKey("d:old", "s1"): 6, itemKey("d:e", "none"): 5]
        let c = ViewCache.make(
            view: view(), origin: "o", lastOnline: ["d:old": 0, "d:off": now - 3600_000], opened: opened, now: now)
        #expect(c.producers.map(\.state.producerId) == ["d:e", "d:off"])
        #expect(c.producers.map(\.lastOnline) == [now, now - 3600_000])
        #expect(c.items.map(\.sessionId) == ["s1", "s2"], "newest opened first; gone sessions and dropped windows left out")
        #expect(c.items[0].items.count == ViewCache.maxItems)
        #expect(c.items[0].items.last?.seq == 399, "the last ones")
        // Round trip, the producers' state included.
        let data = try #require(c.encoded())
        let back = try #require(ViewCache.decode(data, origin: "o", now: now))
        #expect(back == c)
        #expect(back.producers[0].state.workspaces[0].active)
        #expect(back.producers[0].state.files)
        #expect(back.opened == [itemKey("d:e", "s1"): 9, itemKey("d:e", "s2"): 8])
        #expect(back.lastOnline["d:off"] == now - 3600_000)
    }

    @Test func atMostTwentySessionsOfItems() {
        var s = ViewState()
        var p = producer()
        p.sessions = (0..<30).map { sess("x\($0)") }
        s.producers["d:e"] = p
        var opened: [String: Double] = [:]
        for i in 0..<30 {
            s.items[itemKey("d:e", "x\(i)")] = [item(1)]
            opened[itemKey("d:e", "x\(i)")] = Double(i)
        }
        let c = ViewCache.make(view: s, origin: "o", lastOnline: [:], opened: opened, now: now)
        #expect(c.items.count == ViewCache.maxSessions)
        #expect(c.items.first?.sessionId == "x29")
        #expect(c.items.last?.sessionId == "x10")
    }

    @Test func theFileLimitDropsTheOldestOpenedSessionsItemsFirst() throws {
        let c = ViewCache.make(
            view: view(), origin: "o", lastOnline: [:], opened: [itemKey("d:e", "s1"): 1, itemKey("d:e", "s2"): 2], now: now)
        #expect(c.items.map(\.sessionId) == ["s2", "s1"])
        let full = try #require(c.encoded())
        let small = try #require(c.encoded(maxBytes: full.count - 1))
        let back = try #require(ViewCache.decode(small, origin: "o", now: now))
        #expect(back.items.map(\.sessionId) == ["s2"])
        #expect(small.count < full.count)
        var bare = c
        bare.items = []
        let bareSize = try JSONEncoder().encode(bare).count
        let none = try #require(c.encoded(maxBytes: bareSize))
        let noneBack = try #require(ViewCache.decode(none, origin: "o", now: now))
        #expect(noneBack.items.isEmpty)
        #expect(c.encoded(maxBytes: 100) == nil, "the windows alone don't fit")
    }

    @Test func readsBackOnlyItsOwnOriginAndVersionAndDropsStaleWindows() throws {
        let c = ViewCache.make(
            view: view(), origin: "o", lastOnline: ["d:old": 0, "d:off": now - 3600_000], opened: [itemKey("d:off", "s1"): 1, itemKey("d:e", "s1"): 2],
            now: now)
        let data = try #require(c.encoded())
        #expect(ViewCache.decode(data, origin: "other", now: now) == nil)
        #expect(ViewCache.decode(Data("{}".utf8), origin: "o", now: now) == nil)
        #expect(ViewCache.decode(data, origin: "o", now: now)?.items.count == 2)
        let later = try #require(ViewCache.decode(data, origin: "o", now: now - 3600_000 + ViewCache.keepOfflineMs + 1))
        #expect(later.producers.map(\.state.producerId) == ["d:e"])
        #expect(later.items.map(\.producerId) == ["d:e"])
    }

    @Test func aStaleWindowStaysOutAndOnlyAnOpenSocketStampsOnline() {
        var stamps: [String: Double] = ["d:old": 0]
        var v = view()
        let first = ViewCache.make(view: v, origin: "o", lastOnline: stamps, opened: [:], now: now)
        #expect(!first.producers.contains { $0.state.producerId == "d:old" })
        stamps.merge(first.lastOnline, uniquingKeysWith: max)
        // Still in memory, but the next save doesn't give it a fresh week.
        let second = ViewCache.make(view: v, origin: "o", lastOnline: stamps, opened: [:], now: now + 1)
        #expect(!second.producers.contains { $0.state.producerId == "d:old" })
        stamps.merge(second.lastOnline, uniquingKeysWith: max)
        #expect(stamps["d:e"] == now + 1)
        v.status = .reconnecting
        let third = ViewCache.make(view: v, origin: "o", lastOnline: stamps, opened: [:], now: now + 2)
        #expect(third.lastOnline["d:e"] == now + 1, "not seen while the socket is down")
    }

    @Test func noteOpenedKeepsTheNewest() {
        var o: [String: Double] = [:]
        for i in 0..<(ViewCache.maxOpened + 5) { ViewCache.noteOpened(&o, "k\(i)", now: Double(i)) }
        #expect(o.count == ViewCache.maxOpened)
        #expect(o["k0"] == nil)
        #expect(o["k\(ViewCache.maxOpened + 4)"] != nil)
    }
}

@Suite struct SaveDebounceTests {
    @Test func savesFiveSecondsAfterTheLastChangeButAtLeastEveryMinute() {
        var d = SaveDebounce()
        #expect(d.deadline == nil)
        d.changed(at: 100)
        #expect(d.deadline == 105)
        d.changed(at: 103)
        #expect(d.deadline == 108, "a change pushes it back")
        // Changes every second: capped at a minute after the first.
        for t in stride(from: 104.0, through: 170, by: 1) { d.changed(at: t) }
        #expect(d.deadline == 160)
        d.saved()
        #expect(d.deadline == nil)
        d.changed(at: 200)
        #expect(d.deadline == 205)
    }
}

@Suite struct ProtocolVersionTests {
    @Test func decodesVersionInSnapshotAndHelloAndFlagsOutdatedOnlyWhenOnlineAndBelowCurrent() throws {
        let snapText = """
            {"t":"snapshot","producers":[
              {"producerId":"d1:v1","deviceId":"d1","deviceName":"Old Mac","envId":"v1","envName":"Main","online":true,"control":true,"v":1,"workspaces":[],"sessions":[]},
              {"producerId":"d1:v2","deviceId":"d1","deviceName":"New Mac","envId":"v2","envName":"Main","online":true,"control":true,"v":2,"workspaces":[],"sessions":[]},
              {"producerId":"d1:nil","deviceId":"d1","deviceName":"Legacy Relay","envId":"nil","envName":"Main","online":true,"control":true,"workspaces":[],"sessions":[]}
            ]}
            """
        let snap = try #require(ToViewer.decode(snapText))
        var st = viewReducer(ViewState(), .msg(snap))
        #expect(st.producers["d1:v1"]?.v == 1)
        #expect(st.producers["d1:v1"]?.isOutdated == true)
        #expect(st.producers["d1:v2"]?.v == 2)
        #expect(st.producers["d1:v2"]?.isOutdated == false)
        #expect(st.producers["d1:nil"]?.v == nil)
        #expect(st.producers["d1:nil"]?.isOutdated == false)

        // Going offline clears isOutdated even while keeping v.
        st = viewReducer(st, .msg(.offline(producerId: "d1:v1")))
        #expect(st.producers["d1:v1"]?.v == 1)
        #expect(st.producers["d1:v1"]?.isOutdated == false)

        // A forwarded hello carries v and updates isOutdated.
        let helloText = """
            {"t":"fwd","producerId":"d2:e1","msg":{"t":"hello","v":1,"producerId":"d2:e1","deviceId":"d2","deviceName":"Mac","envId":"e1","envName":"Main","control":true}}
            """
        let helloMsg = try #require(ToViewer.decode(helloText))
        st = viewReducer(st, .msg(helloMsg))
        #expect(st.producers["d2:e1"]?.v == 1)
        #expect(st.producers["d2:e1"]?.isOutdated == true)

        // Round-trips through ViewCache without losing v (restored producers start offline).
        let cache = ViewCache.make(view: st, origin: "o", lastOnline: [:], opened: [:], now: 1_000_000)
        let encoded = try #require(cache.encoded())
        let decoded = try #require(ViewCache.decode(encoded, origin: "o", now: 1_000_000))
        let restored = viewReducer(ViewState(), .restore(decoded))
        #expect(restored.producers["d2:e1"]?.v == 1)
        #expect(restored.producers["d2:e1"]?.isOutdated == false)
    }
}
