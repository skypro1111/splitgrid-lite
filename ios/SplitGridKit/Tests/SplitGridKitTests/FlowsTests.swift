import Foundation
import Testing
@testable import SplitGridKit

@Suite struct PaneFollowerTests {
    func state(_ paneSessions: [String], sessions: [String]) -> [String: ProducerState] {
        ["d:e": producer {
            $0.workspaces = [Workspace(id: "w1", name: "W", panes: [Pane(id: "p1", title: "P", sessionIds: paneSessions)])]
            $0.sessions = sessions.map { id in sess(id) }
        }]
    }

    @Test func followsThePaneToItsNextSession() {
        var f = PaneFollower()
        let sel = Selection(producerId: "d:e", sessionId: "s1")
        #expect(f.update(selection: sel, producers: state(["s1"], sessions: ["s1"])) == nil)
        // `/resume` in the pane: a new current session arrives (tree first, session later).
        #expect(f.update(selection: sel, producers: state(["s2", "s1"], sessions: ["s1"])) == nil)
        let next = f.update(selection: sel, producers: state(["s2", "s1"], sessions: ["s1", "s2"]))
        #expect(next == Selection(producerId: "d:e", sessionId: "s2"))
        // And keeps following from there.
        #expect(f.update(selection: next, producers: state(["s2", "s1"], sessions: ["s1", "s2"])) == nil)
        #expect(f.update(selection: next, producers: state(["s3", "s2", "s1"], sessions: ["s1", "s2", "s3"]))?.sessionId == "s3")
    }

    @Test func anOlderSessionPickedByHandIsNotFollowed() {
        var f = PaneFollower()
        let old = Selection(producerId: "d:e", sessionId: "s1")
        #expect(f.update(selection: old, producers: state(["s2", "s1"], sessions: ["s1", "s2"])) == nil)
        #expect(f.update(selection: old, producers: state(["s3", "s2", "s1"], sessions: ["s1", "s2", "s3"])) == nil)
    }

    @Test func settleRunsUntilTheSelectionStopsMoving() {
        var f = PaneFollower()
        let sel = Selection(producerId: "d:e", sessionId: "s1")
        _ = f.update(selection: sel, producers: state(["s1"], sessions: ["s1"]))
        #expect(f.settle(selection: sel, producers: state(["s2", "s1"], sessions: ["s1", "s2"]))?.sessionId == "s2")
        let s2 = Selection(producerId: "d:e", sessionId: "s2")
        let settled = state(["s2", "s1"], sessions: ["s1", "s2"])
        #expect(f.settle(selection: s2, producers: settled) == nil)
    }
}

@Suite struct SpawnTrackerTests {
    let producers = ["d:e": producer()]

    @Test func opensTheNewSessionOnceTheWindowTookTheCommand() {
        var t = SpawnTracker()
        t.start(producerId: "d:e", workspaceId: "w1", launcher: "ccc", cmdId: "c1", at: 0, producers: producers)
        var cmds = ["c1": CmdState(state: .pending, action: .spawn, at: 0)]
        let key = spawnKey("d:e", "w1")
        #expect(t.status(forKey: key, cmds: cmds) == .sending)
        var r = t.tick(now: 1000, producers: producers, cmds: cmds)
        #expect(r.open.isEmpty && r.nextDeadline == SpawnTracker.hintMs)
        cmds["c1"]?.state = .ok
        #expect(t.status(forKey: key, cmds: cmds) == .starting)
        // The old sessions were known when it started: they don't count as the new one.
        r = t.tick(now: 2000, producers: producers, cmds: cmds)
        #expect(r.open.isEmpty)
        var withNew = producers
        withNew["d:e"]!.sessions.insert(sess("s9") { $0.workspaceId = "w1" }, at: 0)
        r = t.tick(now: 3000, producers: withNew, cmds: cmds)
        #expect(r.open == [Selection(producerId: "d:e", sessionId: "s9")])
        #expect(t.spawns.isEmpty)
    }

    @Test func aSubagentOrAnotherWorkspaceIsNotTheNewSession() {
        var t = SpawnTracker()
        t.start(producerId: "d:e", workspaceId: "w1", launcher: "ccc", cmdId: "c1", at: 0, producers: producers)
        var p = producers
        p["d:e"]!.sessions.insert(sess("s1/a") { $0.parentId = "s1" }, at: 0)
        p["d:e"]!.sessions.insert(sess("x") { $0.workspaceId = "w2" }, at: 0)
        let r = t.tick(now: 10, producers: p, cmds: ["c1": CmdState(state: .ok, action: .spawn, at: 0)])
        #expect(r.open.isEmpty && t.spawns.count == 1)
    }

    @Test func aSessionAppearingBeforeTheResultEndsTheHintWithoutOpening() {
        var t = SpawnTracker()
        t.start(producerId: "d:e", workspaceId: "w1", launcher: "ccc", cmdId: "c1", at: 0, producers: producers)
        var p = producers
        p["d:e"]!.sessions.insert(sess("s9"), at: 0)
        let r = t.tick(now: 10, producers: p, cmds: ["c1": CmdState(state: .pending, action: .spawn, at: 0)])
        #expect(r.open.isEmpty && t.spawns.isEmpty)
    }

    @Test func hintsTimeOutErrorsStayUntilDismissed() {
        var t = SpawnTracker()
        t.start(producerId: "d:e", workspaceId: "w1", launcher: "ccc", cmdId: "c1", at: 0, producers: producers)
        t.start(producerId: "d:e", workspaceId: "w2", launcher: "old", cmdId: "c2", at: 0, producers: producers)
        t.start(producerId: "d:e", workspaceId: "w3", launcher: "x", cmdId: nil, at: 0, producers: producers)
        let cmds = ["c1": CmdState(state: .ok, action: .spawn, at: 0), "c2": CmdState(state: .error, error: "unknown_launcher", action: .spawn, at: 0)]
        _ = t.tick(now: SpawnTracker.hintMs, producers: producers, cmds: cmds)
        #expect(t.spawns[spawnKey("d:e", "w1")] == nil)
        #expect(t.status(forKey: spawnKey("d:e", "w2"), cmds: cmds) == .error("unknown_launcher"))
        #expect(t.status(forKey: spawnKey("d:e", "w3"), cmds: cmds) == .error("not connected to the relay"))
        t.dismiss(spawnKey("d:e", "w2"))
        #expect(t.spawns.count == 1)
    }
}

@Suite struct TrackedCmdTests {
    @Test func pendingOkErrorLostOrTimedOut() {
        var s = viewReducer(ViewState(), .status(.open))
        s = viewReducer(s, .cmdSent(id: "c1", action: .listDir, at: 0))
        let t = TrackedCmd(id: "c1", action: .listDir, at: 0, opens: s.opens)
        #expect(t.phase(in: s, now: 1000) == .pending)
        #expect(t.phase(in: s, now: TrackedCmd.waitMs) == .error("no answer from the window"))
        let listing = DirListing(path: "/", home: "/h", dirs: [])
        let done = run([.cmdResult(id: "c1", ok: true, error: nil, data: .listing(listing))], s)
        #expect(t.phase(in: done, now: 1000) == .ok(.listing(listing)))
        let failed = run([.cmdResult(id: "c1", ok: false, error: "bad_folder", data: nil)], s)
        #expect(t.phase(in: failed, now: 1000).errorText == cmdErrorText("bad_folder"))
        // The socket dropped and came back: the result will never come.
        let reopened = viewReducer(viewReducer(s, .status(.reconnecting)), .status(.open))
        #expect(t.phase(in: reopened, now: 1000) == .error("the connection dropped; try again"))
        #expect(TrackedCmd(id: nil, action: .wsCreate, at: 0, opens: 1).phase(in: s, now: 0) == .error("not connected to the relay"))
    }
}

@Suite struct BacklogRequestTests {
    @Test func asksOncePerSelectionAndAgainAfterAnInvalidation() {
        var r = BacklogRequests()
        var ask = false
        let sel = Selection(producerId: "d:e", sessionId: "s1")
        var s = run([.snapshot([producer()])])
        ask = r.shouldOpen(sel, in: s)
        #expect(!ask, "not while connecting")
        s = viewReducer(s, .status(.open))
        ask = r.shouldOpen(sel, in: s)
        #expect(ask)
        ask = r.shouldOpen(sel, in: s)
        #expect(!ask, "once")
        ask = r.shouldOpen(Selection(producerId: "d:e", sessionId: "nope"), in: s)
        #expect(!ask, "unknown session")
        s = run([.backlog(producerId: "d:e", sessionId: "s1", items: [], append: false)], s)
        ask = r.shouldOpen(sel, in: s)
        #expect(!ask, "loaded")
        s = run([.snapshot([producer()])], s)
        ask = r.shouldOpen(sel, in: s)
        #expect(ask, "after a snapshot")
        s = run([.offline(producerId: "d:e"), .fwd(producerId: "d:e", msg: .hello(hello)), .fwd(producerId: "d:e", msg: .session(sess("s1")))], s)
        ask = r.shouldOpen(sel, in: s)
        #expect(ask, "after the window started afresh")
    }
}

@Suite struct SessionAlertTests {
    @Test func waitingAndFinishedChangesOfKnownMainSessions() {
        let working = sess("s1")
        let perm = sess("s1") { $0.state = "waiting"; $0.pending = .permission(key: "k", tool: "Bash", summary: "rm -rf build", options: nil) }
        let question = sess("s1") { $0.state = "waiting"; $0.pending = .question(key: "q", questions: [Question(question: "Which?", options: [])]) }
        #expect(sessionAlert(previous: working, next: perm) == .permission(tool: "Bash", summary: "rm -rf build"))
        #expect(sessionAlert(previous: working, next: question) == .question("Which?"))
        #expect(sessionAlert(previous: perm, next: perm) == nil, "still the same wait")
        #expect(sessionAlert(previous: perm, next: question) == .question("Which?"), "a new question while waiting")
        let waiting = sess("s1") { $0.state = "waiting" }
        let done = sess("s1") { $0.state = "done" }
        let ready = sess("s1") { $0.state = "ready" }
        #expect(sessionAlert(previous: working, next: waiting) == .waiting)
        #expect(sessionAlert(previous: working, next: done) == .finished)
        #expect(sessionAlert(previous: ready, next: done) == nil)
        #expect(sessionAlert(previous: nil, next: perm) == nil, "a new session")
        var sub = perm
        sub.parentId = "p"
        #expect(sessionAlert(previous: working, next: sub) == nil, "subagents never alert")
    }
}

@Suite struct ChatRowTests {
    @Test func pairsResultsWithTheirCalls() {
        let items = [
            Item(id: "u", seq: 1, kind: "user", text: "hi"),
            Item(id: "c1", seq: 2, kind: "tool_call", tool: ItemTool(name: "Bash", summary: "ls"), callId: "x"),
            Item(id: "c2", seq: 3, kind: "tool_call", tool: ItemTool(name: "Read", summary: "a"), callId: "y"),
            Item(id: "r1", seq: 4, kind: "tool_result", text: "ok", callId: "x"),
            Item(id: "r1b", seq: 5, kind: "tool_result", text: "again", callId: "x"),
            Item(id: "r9", seq: 6, kind: "tool_result", text: "orphan", callId: "zzz"),
            Item(id: "a", seq: 7, kind: "assistant", text: "done"),
        ]
        let rows = chatRows(items)
        #expect(rows.map(\.id) == ["u", "c1", "c2", "r1b", "r9", "a"])
        #expect(rows[1] == .tool(call: items[1], result: items[3]))
        #expect(rows[2] == .tool(call: items[2], result: nil))
        #expect(rows[3] == .tool(call: nil, result: items[4]))

        let grouped = groupedChatRows(items)
        #expect(grouped.map(\.id) == ["u", "c1", "a"])
        if case .toolGroup(let tools) = grouped[1] {
            #expect(tools.count == 4)
            #expect(tools[0] == ToolEntry(call: items[1], result: items[3]))
            #expect(tools[1] == ToolEntry(call: items[2], result: nil))
            #expect(tools[2] == ToolEntry(call: nil, result: items[4]))
            #expect(tools[3] == ToolEntry(call: nil, result: items[5]))
        } else {
            Issue.record("expected toolGroup")
        }

        // A single tool call between messages stays a single .tool row, not a group.
        let single = groupedChatRows([items[0], items[1], items[3], items[6]])
        #expect(single.count == 3)
        #expect(single[1] == .tool(call: items[1], result: items[3]))
    }

    @Test func pendingSignatureChangesWithWhatIsAsked() {
        let a = Pending.permission(key: "k", tool: "Bash", summary: "ls", options: nil)
        let b = Pending.permission(key: "k2", tool: "Bash", summary: "ls", options: nil)
        #expect(pendingSignature(a) == pendingSignature(a))
        #expect(pendingSignature(a) != pendingSignature(b))
        #expect(pendingSignature(nil) == "")
    }
}

@Suite struct RowWindowTests {
    func rows(_ ids: Range<Int>) -> [ChatRow] { ids.map { .message(Item(id: "r\($0)", seq: Double($0), kind: "assistant", text: "t")) } }

    @Test func showsTheLastPageThenAPageMoreAtATime() {
        var w = RowWindow()
        let all = rows(0..<100)
        #expect(w.start(in: all) == 70)
        w.settle(all)
        #expect(w.firstId == "r70")
        #expect(w.showEarlier(all) == "r70", "the row to keep in place")
        #expect(w.start(in: all) == 40)
        w.showEarlier(all)
        w.showEarlier(all)
        #expect(w.start(in: all) == 0)
        #expect(!w.hasEarlier(in: all))
        #expect(w.showEarlier(all) == nil)
    }

    @Test func rowsArrivingAtTheEndKeepTheTop() {
        var w = RowWindow()
        w.settle(rows(0..<40))
        #expect(w.start(in: rows(0..<45)) == 10, "the same first row")
        #expect(w.start(in: rows(200..<210)) == 0, "started over: its last page")
    }

    @Test func aShortChatShowsEverything() {
        var w = RowWindow()
        w.settle([])
        #expect(w.firstId == nil)
        #expect(w.start(in: rows(0..<5)) == 0)
        #expect(!w.hasEarlier(in: rows(0..<5)))
    }
}

@Suite struct AgentLauncherTests {
    let ls = [
        Launcher(cmd: "ccc", agent: "claude"), Launcher(cmd: "ggg", agent: "antigravity"), Launcher(cmd: "ппп", agent: "antigravity"),
        Launcher(cmd: "ссс", agent: "claude"), Launcher(cmd: "claude", agent: "claude"), Launcher(cmd: "agy", agent: "antigravity"),
        Launcher(cmd: "codex", agent: "codex"), Launcher(cmd: "mytool"),
    ]

    @Test func oneEntryPerAgentWithTheChosenCommand() {
        #expect(agentLaunchers(ls, chosen: [:]).map(\.cmd) == ["claude", "agy", "codex", "mytool"])
        #expect(agentLaunchers(ls, chosen: ["claude": "ccc", "antigravity": "ппп"]).map(\.cmd) == ["ccc", "ппп", "codex", "mytool"])
        // A choice this window lacks, and an agent without its own command: the default, else the first wrapper.
        let only = [Launcher(cmd: "ggg", agent: "antigravity"), Launcher(cmd: "claude", agent: "claude")]
        #expect(agentLaunchers(only, chosen: ["claude": "ccc"]).map(\.cmd) == ["claude", "ggg"])
    }

    @Test func aChosenCommandOfNoKnownAgentStartsTheAgent() {
        let r = agentLaunchers(ls, chosen: ["claude": "mytool"])
        #expect(r.map(\.cmd) == ["mytool", "agy", "codex"])
        #expect(r[0].agent == "claude")
        // Another agent's wrapper doesn't.
        #expect(agentLaunchers(ls, chosen: ["claude": "ggg"]).map(\.cmd) == ["claude", "agy", "codex", "mytool"])
    }

    @Test func typedCommands() {
        #expect(cleanAgentCommands(["claude": " ccc ", "antigravity": "agy", "codex": "  "]) == ["claude": "ccc"])
        #expect(offersCommand(ls, agent: "claude", cmd: "ccc"))
        #expect(offersCommand(ls, agent: "claude", cmd: "mytool"))
        #expect(!offersCommand(ls, agent: "claude", cmd: "ggg"))
        #expect(!offersCommand(ls, agent: "claude", cmd: "nope"))
        #expect(commandAgents([]) == ["claude", "antigravity", "codex"])
        #expect(commandAgents(ls + [Launcher(cmd: "oc", agent: "opencode")]) == ["claude", "antigravity", "codex", "opencode"])
    }
}
