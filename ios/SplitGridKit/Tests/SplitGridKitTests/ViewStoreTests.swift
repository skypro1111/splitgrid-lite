import Foundation
import Testing
@testable import SplitGridKit

@Suite struct ViewReducerTests {
    @Test func appliesItemDeltasOnlyOnTopOfALoadedBacklog() {
        let k = itemKey("d:e", "s1")
        var s = run([.snapshot([producer()])])
        s = run([.fwd(producerId: "d:e", msg: .items(sessionId: "s1", reset: false, items: [item(5)]))], s)
        #expect(s.items[k] == nil)
        s = run([.backlog(producerId: "d:e", sessionId: "s1", items: [item(1), item(2)], append: false)], s)
        s = run([.backlog(producerId: "d:e", sessionId: "s1", items: [item(3)], append: true)], s)
        s = run([.fwd(producerId: "d:e", msg: .items(sessionId: "s1", reset: false, items: [item(4), item(2)]))], s)
        #expect(s.items[k]?.map(\.seq) == [1, 2, 3, 4])
        // A new snapshot (reconnect) invalidates the cache until the next backlog.
        let before = s.resets
        s = run([.snapshot([producer()])], s)
        #expect(!s.loaded.contains(k))
        #expect(s.items[k]?.count == 4)
        #expect(s.resets == before + 1)
    }

    @Test func aResetItemsFrameReplacesAndLoads() {
        let k = itemKey("d:e", "s1")
        var s = run([.snapshot([producer()]), .backlog(producerId: "d:e", sessionId: "s1", items: [item(1), item(2)], append: false)])
        s = run([.fwd(producerId: "d:e", msg: .items(sessionId: "s1", reset: true, items: [item(7)]))], s)
        #expect(s.items[k]?.map(\.seq) == [7])
        #expect(s.loaded.contains(k))
    }

    @Test func helloAfterOfflineSyncsAfreshOfflineGreysRemovedDrops() {
        var s = run([.snapshot([producer()]), .offline(producerId: "d:e")])
        #expect(s.producers["d:e"]?.online == false)
        #expect(s.producers["d:e"]?.sessions.count == 2)
        var h = hello
        h.control = false
        s = run([.fwd(producerId: "d:e", msg: .hello(h))], s)
        // Its last state stays on screen until the sync it now answers ends (PROTOCOL.md).
        let p = s.producers["d:e"]!
        #expect(p.online && !p.control && p.sessions.count == 2 && p.workspaces.count == 1)
        #expect(s.syncing["d:e"] == SyncProgress())
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .session(sess("s2"))), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s2"])
        #expect(s.producers["d:e"]?.workspaces.isEmpty == true)
        #expect(s.syncing["d:e"] == nil)
        s = run([.removed(producerId: "d:e")], s)
        #expect(s.producers["d:e"] == nil)
    }

    @Test func aFreshHelloDropsTheWindowsLoadedBacklogsAndCountsAReset() {
        let k = itemKey("d:e", "s1")
        var s = run([.snapshot([producer()]), .backlog(producerId: "d:e", sessionId: "s1", items: [item(1)], append: false)])
        let before = s.resets
        s = run([.offline(producerId: "d:e"), .fwd(producerId: "d:e", msg: .hello(hello))], s)
        #expect(!s.loaded.contains(k))
        #expect(s.resets == before + 1)
        // A repeated hello on a live window keeps them.
        s = run([.backlog(producerId: "d:e", sessionId: "s1", items: [item(1)], append: false), .fwd(producerId: "d:e", msg: .hello(hello))], s)
        #expect(s.loaded.contains(k))
    }

    @Test func aSessionUpdateCarriesItsTasks() {
        let tasks = [AgentTask(id: "b1", kind: "shell", title: "npm run dev", state: "running", startedAt: 5, background: true)]
        var s = run([.snapshot([producer()])])
        s = run([.fwd(producerId: "d:e", msg: .session(sess("s1") { $0.tasks = tasks }))], s)
        #expect(s.producers["d:e"]?.sessions.first { $0.id == "s1" }?.tasks == tasks)
        #expect(s.producers["d:e"]?.sessions.first { $0.id == "s2" }?.tasks == nil)
        var done = tasks[0]
        done.state = "done"
        done.endedAt = 9
        s = run([.fwd(producerId: "d:e", msg: .session(sess("s1") { $0.tasks = [done] }))], s)
        #expect(s.producers["d:e"]?.sessions.first { $0.id == "s1" }?.tasks?.first?.state == "done")
    }

    @Test func aNewSessionGoesFirst() {
        var s = run([.snapshot([producer()])])
        s = run([.fwd(producerId: "d:e", msg: .session(sess("s3")))], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s3", "s1", "s2"])
    }

    @Test func aParentsGoneAlsoDropsItsSubagentSessionsAndTheirItems() {
        let sessions = [sess("s1"), sess("s1/a") { $0.parentId = "s1"; $0.taskId = "t1" }, sess("s2")]
        var s = run([.snapshot([producer { $0.sessions = sessions }]), .backlog(producerId: "d:e", sessionId: "s1/a", items: [item(1)], append: false)])
        s = run([.fwd(producerId: "d:e", msg: .gone(sessionId: "s1"))], s)
        #expect(s.producers["d:e"]?.sessions.map(\.id) == ["s2"])
        #expect(s.items[itemKey("d:e", "s1/a")] == nil)
        #expect(!s.loaded.contains(itemKey("d:e", "s1/a")))
    }

    @Test func matchesCommandResultsToSentCommands() {
        var s = viewReducer(ViewState(), .cmdSent(id: "c1", action: .prompt, at: 0))
        s = run([.cmdResult(id: "c1", ok: false, error: "control is off", data: nil), .cmdResult(id: "zz", ok: true, error: nil, data: nil)], s)
        #expect(s.cmds == ["c1": CmdState(state: .error, error: "control is off", action: .prompt, at: 0)])
    }

    @Test func statusChangesCountOpensAndDropLoaded() {
        var s = viewReducer(ViewState(), .status(.open))
        #expect(s.opens == 1)
        s = run([.snapshot([producer()]), .backlog(producerId: "d:e", sessionId: "s1", items: [], append: false)], s)
        s = viewReducer(s, .status(.reconnecting))
        #expect(s.loaded.isEmpty)
        s = viewReducer(s, .status(.open))
        #expect(s.opens == 2)
    }

    @Test func mutesFrameIsANoOpInViewReducerAndDoesNotAlert() {
        let s = run([.snapshot([producer()])])
        var m = MuteSet(all: true)
        m.setWorkspace("d:e", "w1", muted: true)
        #expect(viewReducer(s, .msg(.mutes(m))) == s)
        #expect(viewAlert(before: s, .mutes(m)) == nil)
    }
}

@Suite struct TreeGroupingTests {
    @Test func groupsDeviceEnvWorkspacePaneWithWaitingCountsNewestFirst() {
        let other = producer {
            $0.producerId = "d:e2"
            $0.envId = "e2"
            $0.envName = "Second"
            $0.online = false
            $0.workspaces = []
            $0.sessions = [sess("x") { $0.paneId = "gone"; $0.state = "waiting" }]
        }
        let devs = buildTree(["d:e2": other, "d:e": producer()])
        #expect(devs.count == 1)
        let dev = devs[0]
        #expect(dev.waiting == 2)
        #expect(dev.envs.map(\.producer.envName) == ["Env", "Second"])
        let pane = dev.envs[0].workspaces[0].panes[0]
        #expect(pane.sessions.map(\.id) == ["s2", "s1"])
        #expect(pane.waiting == 1)
        #expect(dev.envs[1].workspaces[0].name == "Other")
        #expect(dev.online)
    }

    @Test func nestsSubagentSessionsUnderTheirParentNeverAsRowsOfTheirOwn() {
        let sessions = [
            // A snapshot is sorted by updatedAt, so children can come before their parent.
            sess("s1/b") { $0.parentId = "s1"; $0.taskId = "tb"; $0.startedAt = 9; $0.state = "done" },
            sess("s1/a") { $0.parentId = "s1"; $0.taskId = "ta"; $0.startedAt = 5; $0.state = "working" },
            sess("s1/c") { $0.parentId = "s1"; $0.taskId = "tc"; $0.startedAt = 7; $0.state = "working" },
            sess("s1") { $0.startedAt = 1 },
            sess("s2") { $0.startedAt = 2; $0.state = "waiting" },
            sess("x/a") { $0.parentId = "x"; $0.taskId = "tx"; $0.startedAt = 3; $0.paneId = "p1" },
        ]
        let dev = buildTree(["d:e": producer { $0.sessions = sessions }])[0]
        let env = dev.envs[0]
        let pane = env.workspaces[0].panes[0]
        // The orphan (parent unknown) stays reachable as a row; the children of s1 do not become rows.
        #expect(pane.sessions.map(\.id) == ["x/a", "s2", "s1"])
        #expect(pane.subs["s1"]?.map(\.id) == ["s1/c", "s1/a", "s1/b"])
        #expect(pane.subs["s2"] == nil)
        #expect(env.workspaces.count == 1)
        #expect(env.sessionCount == 3)
        #expect(pane.waiting == 1)
        let split = splitSubs(pane.subs["s1"]!)
        #expect(split.running.map(\.id) == ["s1/c", "s1/a"])
        #expect(split.finished.map(\.id) == ["s1/b"])
        // An ended parent's subagents are no longer read: all of them fold, whatever their last state.
        #expect(splitSubs(pane.subs["s1"]!, parent: sess("s1") { $0.state = "ended" }).running.isEmpty)
    }

    @Test func nestsSubagentSessionsOfAParentWhosePaneIsNotInTheTree() {
        let sessions = [sess("s1") { $0.paneId = "gone" }, sess("s1/a") { $0.parentId = "s1"; $0.taskId = "ta"; $0.paneId = "gone"; $0.startedAt = 4 }]
        let ws = buildTree(["d:e": producer { $0.workspaces = []; $0.sessions = sessions }])[0].envs[0].workspaces
        #expect(ws.map(\.name) == ["Other"])
        #expect(ws[0].panes[0].sessions.map(\.id) == ["s1"])
        #expect(ws[0].panes[0].subs["s1"]?.map(\.id) == ["s1/a"])
        #expect(!ws[0].real)
    }

    @Test func equalStartTimesKeepTheirOrder() {
        let sessions = (1...6).map { n in sess("s\(n)") { $0.paneId = "gone" } }
        let pane = buildTree(["d:e": producer { $0.workspaces = []; $0.sessions = sessions }])[0].envs[0].workspaces[0].panes[0]
        #expect(pane.sessions.map(\.id) == ["s1", "s2", "s3", "s4", "s5", "s6"])
    }

    @Test func listsWorkspacesWithoutSessionsTooAndMarksTheOtherGroup() {
        let p = producer {
            $0.workspaces.append(Workspace(id: "w2", name: "Empty", panes: []))
            $0.sessions = [sess("s1"), sess("x") { $0.paneId = "gone" }]
        }
        let ws = buildTree(["d:e": p])[0].envs[0].workspaces
        #expect(ws.map(\.name) == ["W", "Empty", "Other"])
        #expect(ws.map(\.panes.count) == [1, 0, 1])
        #expect(ws.map(\.real) == [true, true, false])
    }

    @Test func carriesTheFolderAndTheActiveMark() {
        let p = producer {
            $0.workspaces = [
                Workspace(id: "w1", name: "W", cwd: "/src/w", panes: [Pane(id: "p1", title: "P", sessionIds: ["s2", "s1"])], active: true),
                Workspace(id: "w2", name: "Empty", panes: []),
            ]
        }
        let ws = buildTree(["d:e": p])[0].envs[0].workspaces
        #expect(ws.map(\.cwd) == ["/src/w", nil])
        #expect(ws.map(\.active) == [true, false])
    }
}

@Suite struct LaunchersAndCommandsTests {
    let cmds = [SlashCommand(name: "compact", source: "builtin")]

    @Test func takesLaunchersFromHelloAndKeepsCommandsPerSessionUntilTheSessionOrTheWindowGoes() {
        var h = hello
        h.launchers = [Launcher(cmd: "ccc", agent: "claude")]
        var s = run([
            .snapshot([producer { $0.sessions = [sess("s1"), sess("s1/a") { $0.parentId = "s1" }, sess("s2")] }]),
            .fwd(producerId: "d:e", msg: .hello(h)),
            .fwd(producerId: "d:e", msg: .commands(sessionId: "s1", commands: cmds, resumable: nil)),
            .fwd(producerId: "d:e", msg: .commands(sessionId: "s1/a", commands: cmds, resumable: nil)),
            .fwd(producerId: "d:e", msg: .commands(sessionId: "s2", commands: cmds, resumable: nil)),
        ])
        #expect(s.producers["d:e"]?.launchers == [Launcher(cmd: "ccc", agent: "claude")])
        #expect(Set(s.producers["d:e"]?.commands?.keys ?? [:].keys) == ["s1", "s1/a", "s2"])
        // A repeated hello keeps them and replaces the launchers.
        s = run([.fwd(producerId: "d:e", msg: .hello(hello))], s)
        #expect(s.producers["d:e"]?.launchers == nil)
        #expect(s.producers["d:e"]?.commands?.count == 3)
        s = run([.fwd(producerId: "d:e", msg: .gone(sessionId: "s1"))], s)
        #expect(Set(s.producers["d:e"]?.commands?.keys ?? [:].keys) == ["s2"])
        // A hello after offline starts the window afresh: its commands stay until its sync ends without them.
        s = run([.offline(producerId: "d:e"), .fwd(producerId: "d:e", msg: .hello(hello))], s)
        #expect(s.producers["d:e"]?.commands?.count == 1)
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .session(sess("s2"))), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.commands?.isEmpty == true)
    }

    @Test func keepsTheResumableListWithTheCommands() {
        let resumable = [Resumable(id: "old-1", title: "Earlier work", updatedAt: 5, prompts: 2)]
        var s = run([
            .snapshot([producer { $0.sessions = [sess("s1"), sess("s2")]; $0.resumable = ["s2": resumable] }]),
            .fwd(producerId: "d:e", msg: .commands(sessionId: "s1", commands: cmds, resumable: resumable)),
        ])
        #expect(s.producers["d:e"]?.resumable == ["s1": resumable, "s2": resumable])
        s = run([.fwd(producerId: "d:e", msg: .commands(sessionId: "s2", commands: cmds, resumable: nil))], s)
        #expect(s.producers["d:e"]?.resumable == ["s1": resumable])
        #expect(s.producers["d:e"]?.commands?["s2"] == cmds)
        s = run([.fwd(producerId: "d:e", msg: .hello(hello))], s)
        #expect(s.producers["d:e"]?.resumable == ["s1": resumable])
        s = run([.fwd(producerId: "d:e", msg: .gone(sessionId: "s1"))], s)
        #expect((s.producers["d:e"]?.resumable ?? [:]).isEmpty)
        s = run([.fwd(producerId: "d:e", msg: .commands(sessionId: "s2", commands: cmds, resumable: resumable))], s)
        s = run([.offline(producerId: "d:e"), .fwd(producerId: "d:e", msg: .hello(hello))], s)
        #expect(s.producers["d:e"]?.resumable?["s2"] == resumable)
        s = run([.fwd(producerId: "d:e", msg: .tree([])), .fwd(producerId: "d:e", msg: .session(sess("s2"))), .fwd(producerId: "d:e", msg: .synced)], s)
        #expect(s.producers["d:e"]?.resumable?.isEmpty == true)
    }
}

@Suite struct WorkspaceManagementStateTests {
    @Test func keepsTheDataOfACmdResultOnTheCommand() {
        var s = viewReducer(ViewState(), .cmdSent(id: "c1", action: .listDir, at: 5))
        s = viewReducer(s, .cmdSent(id: "c2", action: .wsCreate, at: 6))
        s = viewReducer(s, .cmdSent(id: "c3", action: .wsRename, at: 7))
        #expect(s.cmds["c1"] == CmdState(state: .pending, action: .listDir, at: 5))
        let listing = DirListing(path: "/h/u", parent: "/h", home: "/h/u", dirs: ["a"])
        s = run(
            [
                .cmdResult(id: "c1", ok: true, error: nil, data: .listing(listing)),
                .cmdResult(id: "c2", ok: true, error: nil, data: .workspace(id: "w9")),
                .cmdResult(id: "c3", ok: false, error: "bad_name", data: nil),
            ], s)
        #expect(s.cmds["c1"] == CmdState(state: .ok, data: .listing(listing), action: .listDir, at: 5))
        #expect(s.cmds["c2"]?.data == .workspace(id: "w9"))
        #expect(s.cmds["c3"] == CmdState(state: .error, error: "bad_name", action: .wsRename, at: 7))
    }

    @Test func oldFinishedCommandsAreForgottenPendingOnesKept() {
        var s = viewReducer(ViewState(), .cmdSent(id: "old", action: .prompt, at: 0))
        s = viewReducer(s, .cmdSent(id: "done", action: .prompt, at: 0))
        s = run([.cmdResult(id: "done", ok: true, error: nil, data: nil)], s)
        s = viewReducer(s, .cmdSent(id: "new", action: .prompt, at: 11 * 60_000))
        #expect(Set(s.cmds.keys) == ["old", "new"])
    }
}

@Suite struct MergeItemsTests {
    @Test func upsertsByIdOrdersBySeqStablyAndCaps() {
        let a = [item(1), item(3)]
        var replaced = item(3)
        replaced.text = "new"
        let out = mergeItems(a, [item(2), replaced, item(2, id: "dup-seq")], cap: 10)
        #expect(out.map(\.id) == ["i1", "i2", "dup-seq", "i3"])
        #expect(out.last?.text == "new")
        #expect(mergeItems([], (1...10).map { item(Double($0)) }, cap: 3).map(\.seq) == [8, 9, 10])
    }
}
