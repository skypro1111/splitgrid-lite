import Foundation
import Testing
@testable import SplitGridKit

@Suite struct RecentTests {
    @Test func latestActivityFirstWithoutReadyOrSubagents() {
        let a = producer { p in
            p.sessions = [
                sess("s1") { $0.updatedAt = 10; $0.state = "done" },
                sess("s2") { $0.updatedAt = 30; $0.state = "ready" },
                sess("s3") { $0.updatedAt = 40; $0.parentId = "s1" },
                sess("s4") { $0.updatedAt = 20; $0.state = "ended"; $0.workspaceId = "gone" },
            ]
        }
        var b = producer { p in
            p.producerId = "d:f"
            p.envName = "Other"
            p.sessions = [sess("t1") { $0.updatedAt = 15; $0.state = "working" }]
        }
        b.online = false
        let list = recentSessions(["d:e": a, "d:f": b])
        #expect(list.map(\.session.id) == ["s4", "t1", "s1"])
        #expect(list[0].workspaceName == nil)
        #expect(list[2].workspaceName == "W")
        #expect((list[1].envName, list[1].online) == ("Other", false))
        #expect(recentSessions(["d:e": a, "d:f": b], limit: 1).count == 1)
    }

    @Test func aSubagentWhoseParentIsGoneIsListed() {
        let p = producer { p in p.sessions = [sess("x") { $0.parentId = "nope"; $0.state = "done" }] }
        #expect(recentSessions(["d:e": p]).map(\.session.id) == ["x"])
    }

    @Test func recentWorkspacesOrdersByActivityAndIncludesActiveOrBrowserWorkspaces() {
        let p = producer { p in
            p.workspaces = [
                Workspace(id: "w-idle", name: "Idle", panes: [], active: false),
                Workspace(id: "w-browser", name: "Web", panes: [], browserPanes: [BrowserPane(id: "b1", title: "App", url: "http://localhost:3000")], active: true),
                Workspace(id: "w-old", name: "Old", panes: [], active: false),
                Workspace(id: "w-hot", name: "Hot", panes: [], sshPanes: [SshPane(id: "s1", title: "prod")], active: false),
            ]
            p.sessions = [
                sess("a1") { $0.workspaceId = "w-old"; $0.updatedAt = 100; $0.state = "done" },
                sess("a2") { $0.workspaceId = "w-hot"; $0.updatedAt = 500; $0.state = "waiting" },
                sess("a3") { $0.workspaceId = "w-hot"; $0.parentId = "a2"; $0.updatedAt = 900; $0.state = "working" },
            ]
        }
        let list = recentWorkspaces(["d:e": p])
        #expect(list.map(\.workspaceId) == ["w-hot", "w-old", "w-browser"])
        #expect(list[0].sessionCount == 1 && list[0].waiting == 1 && list[0].sshCount == 1 && list[0].updatedAt == 500)
        #expect(list[2].browserCount == 1 && list[2].active && list[2].updatedAt == nil)
    }
}

@Suite struct SentPromptTests {
    @Test func showsUntilAUserItemFollowsOrTheCommandFails() {
        let before = [item(1), item(2)]
        let sp = SentPrompt(text: "go", cmdId: "c1", items: before)
        #expect(sp.afterSeq == 2)
        #expect(sp.shows(items: before, cmd: CmdState(state: .ok, action: .prompt, at: 0)))
        #expect(sp.shows(items: before + [item(3)], cmd: nil), "a reply is not the prompt")
        var user = item(4)
        user.kind = "user"
        #expect(!sp.shows(items: before + [user], cmd: nil))
        #expect(!sp.shows(items: before, cmd: CmdState(state: .error, error: "offline", action: .prompt, at: 0)))
        #expect(SentPrompt(text: "x", cmdId: "c", items: []).afterSeq == -1)
    }
}
