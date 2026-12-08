import Foundation
import Testing
@testable import SplitGridKit

func opts(_ n: Int) -> [QuestionOption] { (1...max(n, 1)).prefix(n).map { QuestionOption(label: "o\($0)") } }
let single = Question(question: "One?", options: opts(3))
let multi = Question(question: "Many?", multi: true, options: opts(4))

@Suite struct AnswerFormTests {
    @Test func singleReplacesMultiTogglesInOrder() {
        var f = emptyForm(1)[0]
        f = toggle(single, f, 2)
        f = toggle(single, f, 3)
        #expect(f.picks == [3])
        var m = emptyForm(1)[0]
        for n in [4, 1, 2, 4] { m = toggle(multi, m, n) }
        #expect(m.picks == [1, 2])
    }

    @Test func buildsAnswersOnlyWhenEveryQuestionIsAnswered() {
        var form = emptyForm(2)
        #expect(buildAnswers([single, multi], form) == nil)
        form[0] = toggle(single, form[0], 2)
        #expect(buildAnswers([single, multi], form) == nil)
        form[1] = toggle(multi, toggle(multi, form[1], 3), 1)
        #expect(buildAnswers([single, multi], form) == [Answer(picks: [2]), Answer(picks: [1, 3])])
    }

    @Test func otherReplacesThePickAndNeedsTextWithin2KiB() {
        var f = toggle(single, emptyForm(1)[0], 1)
        f = chooseOther(f)
        #expect(!isAnswered(single, f))
        f.otherText = "  my own  "
        #expect(buildAnswers([single], [f]) == [Answer(picks: [], other: "my own")])
        var long = f
        long.otherText = String(repeating: "é", count: 1025)
        #expect(!isAnswered(single, long))
        // Picking an option again leaves Other.
        #expect(buildAnswers([single], [toggle(single, f, 3)]) == [Answer(picks: [3])])
    }

    @Test func isAnswerableOnlyWithAKeyAndOptionsADigitCanReach() {
        #expect(answerable(.question(key: "k", questions: [single, multi])))
        #expect(!answerable(.question(key: nil, questions: [single, multi])))
        #expect(!answerable(.question(key: "k", questions: [Question(question: "x", options: opts(10))])))
        #expect(!answerable(.question(key: "k", questions: [])))
        #expect(answerable(.question(key: "k", questions: [Question(question: "free", options: [])])))
        #expect(!answerable(.question(key: "k", questions: [Question(question: "free", multi: true, options: [])])))
        #expect(answerable(.permission(key: "k", tool: "Bash", summary: "ls", options: nil)))
        #expect(!answerable(.permission(key: nil, tool: "Bash", summary: "ls", options: nil)))
    }

    @Test func turnsErrorCodesIntoReadableWords() {
        #expect(cmdErrorText("stale_pending").contains("changed or was already answered"))
        #expect(cmdErrorText("bad_answer").contains("doesn't fit"))
        #expect(cmdErrorText("unknown_launcher").contains("no longer offers this launcher"))
        #expect(cmdErrorText("unknown_workspace").contains("no longer open"))
        #expect(cmdErrorText("unsupported_agent").contains("only for Claude Code"))
        #expect(cmdErrorText("control is off in this window") == "Control is off in this window.")
        #expect(cmdErrorText("Done!") == "Done!")
        #expect(cmdErrorText(nil).contains("refused"))
        #expect(cmdErrorText("  ").contains("refused"))
        #expect(cmdErrorText("bad_folder").lowercased().contains("folder"))
        #expect(cmdErrorText("bad_name: too long").contains("1 to 100"))
        #expect(cmdErrorText("session_ended").contains("no longer runs"))
        #expect(cmdErrorText("control_disabled").contains("Control is off"))
    }
}

let cmdList = ["clear", "compact", "context", "init", "review", "security-review", "tools:Review-pr"].map { SlashCommand(name: $0) }
func cmd(_ name: String, _ args: String? = nil) -> SlashCommand { SlashCommand(name: name, source: "builtin", args: args) }

@Suite struct SlashMenuTests {
    @Test func opensOnlyWhileTheNameAfterALeadingSlashIsTyped() {
        #expect(slashQuery("") == nil)
        #expect(slashQuery("hello /x") == nil)
        #expect(slashQuery("/") == "")
        #expect(slashQuery("/rev") == "rev")
        #expect(slashQuery("/review ") == nil)
        #expect(slashQuery("/review\n") == nil)
    }

    @Test func filtersByPrefixThenSubstringCaseInsensitive() {
        #expect(filterCommands(cmdList, "") == cmdList)
        #expect(filterCommands(cmdList, "REV").map(\.name) == ["review", "security-review", "tools:Review-pr"])
        #expect(filterCommands(cmdList, "co").map(\.name) == ["compact", "context"])
        #expect(filterCommands(cmdList, "ont").map(\.name) == ["context"])
        #expect(filterCommands(cmdList, "zzz").isEmpty)
    }

    @Test func fillsTheNameWithATrailingSpaceWhenItTakesArguments() {
        #expect(pickCommand("/co", cmd("compact", "[instructions]")) == "/compact ")
        #expect(pickCommand("/co", cmd("context")) == "/context")
        #expect(pickCommand("/", cmd("review")) == "/review")
        #expect(pickCommand("fix the tests", cmd("review", "[pr]")) == "/review fix the tests")
        #expect(pickCommand("fix the tests", cmd("review")) == "/review fix the tests")
        #expect(pickCommand("", cmd("review")) == "/review")
        #expect(pickCommand("/rev 12", cmd("review")) == "/review 12")
        #expect(sourceLabel("") == "other")
        #expect(sourceLabel("a-very-long-source-name") == "a-very-long-")
    }
}

@Suite struct ResumePickerTests {
    let entries = [
        Resumable(id: "a1b2-0001", title: "Fix the login redirect", updatedAt: 3, prompts: 4),
        Resumable(id: "c3d4-0002", title: "Add CSV export", updatedAt: 2),
        Resumable(id: "e5f6-0003", title: "Login page copy", updatedAt: 1),
    ]

    @Test func opensAfterResumeSpaceAndTakesTheRestAsTheFilter() {
        #expect(resumeQuery("/resume") == nil)
        #expect(resumeQuery("/resumes ") == nil)
        #expect(resumeQuery(" /resume ") == nil)
        #expect(resumeQuery("/resume ") == "")
        #expect(resumeQuery("/resume  login ") == "login")
        #expect(resumeQuery("/resume\tcsv") == "csv")
    }

    @Test func filtersByTitleOrAPastedIdPrefix() {
        #expect(filterResumable(entries, "") == entries)
        #expect(filterResumable(entries, "LOGIN").map(\.id) == ["a1b2-0001", "e5f6-0003"])
        #expect(filterResumable(entries, "c3d4").map(\.id) == ["c3d4-0002"])
        #expect(filterResumable(entries, "0002").isEmpty)
        #expect(filterResumable(entries, "zzz").isEmpty)
        #expect(resumePrompt(entries[0]) == "/resume a1b2-0001")
    }

    @Test func addsResumeOnlyWhenThereIsAListAndTheCommandsLackIt() {
        #expect(withResume(cmdList, nil) == cmdList)
        #expect(withResume(cmdList, []).map(\.name) == ["clear", "compact", "context", "init", "resume", "review", "security-review", "tools:Review-pr"])
        #expect(withResume([cmd("clear")], entries).map(\.name) == ["clear", "resume"])
        let has = [cmd("resume", "[id]")]
        #expect(withResume(has, entries) == has)
    }

    @Test func saysHowLongAgoInCalendarDays() {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(identifier: "Europe/Kyiv")!
        func at(_ y: Int, _ mo: Int, _ d: Int, _ h: Int = 0, _ mi: Int = 0) -> Double {
            cal.date(from: DateComponents(year: y, month: mo, day: d, hour: h, minute: mi))!.timeIntervalSince1970 * 1000
        }
        let now = at(2026, 6, 10, 15)
        #expect(relativeTime(now + 5000, now: now, calendar: cal) == "just now")
        #expect(relativeTime(now - 30_000, now: now, calendar: cal) == "just now")
        #expect(relativeTime(now - 5 * 60_000, now: now, calendar: cal) == "5 min ago")
        #expect(relativeTime(at(2026, 6, 10, 9, 30), now: now, calendar: cal) == "5 h ago")
        #expect(relativeTime(at(2026, 6, 9, 23), now: now, calendar: cal) == "yesterday")
        #expect(relativeTime(at(2026, 6, 9, 1), now: now, calendar: cal) == "yesterday")
        #expect(relativeTime(at(2026, 6, 6, 12), now: now, calendar: cal) == "4 days ago")
        #expect(relativeTime(at(2026, 6, 1, 12), now: now, calendar: cal) == "Jun 1")
        #expect(relativeTime(at(2025, 12, 24), now: now, calendar: cal) == "Dec 24, 2025")
        // Just after midnight, an hour ago is still minutes, not "yesterday".
        #expect(relativeTime(at(2026, 6, 9, 23, 50), now: at(2026, 6, 10, 0, 20), calendar: cal) == "30 min ago")
    }

    @Test func shortAgesAndAgentLabels() {
        #expect(shortAge(0, now: 30_000) == "now")
        #expect(shortAge(0, now: 5 * 60_000) == "5m")
        #expect(shortAge(0, now: 3 * 3_600_000) == "3h")
        #expect(shortAge(0, now: 2 * 86_400_000) == "2d")
        #expect(agentLabel("claude") == "Claude Code")
        #expect(agentLabel("gemini") == "Gemini")
        #expect(agentLabel("") == "Agent")
    }
}

func task(_ id: String, _ kind: String, _ state: String, start: Double? = nil, end: Double? = nil) -> AgentTask {
    AgentTask(id: id, kind: kind, title: id, state: state, startedAt: start, endedAt: end)
}
func tsess(_ tasks: [AgentTask]?, _ state: String = "working") -> Session { sess("s1") { $0.tasks = tasks; $0.state = state } }

@Suite struct SessionTasksTests {
    @Test func countsRunningSubagentsAndShellsAndTheFinishedOnes() {
        let s = tsess([task("a", "subagent", "running"), task("b", "subagent", "running"), task("c", "shell", "running"), task("d", "shell", "done"), task("e", "subagent", "failed")])
        #expect(taskCounts(s) == TaskCounts(subagents: 2, shells: 1, other: 0, finished: 2, unknown: 0))
        #expect(taskSummary(s) == "2 subagents · 1 shell running · 2 finished")
        #expect(taskSummary(tsess([task("a", "shell", "killed")])) == "1 finished")
        #expect(taskSummary(tsess([task("a", "workflow", "running")])) == "1 task running")
    }

    @Test func aSessionWithoutTasksHasNone() {
        #expect(taskSummary(tsess(nil)) == nil)
        #expect(taskSummary(tsess([])) == nil)
        #expect(runningTasks(tsess(nil)).isEmpty)
    }

    @Test func nothingOfAnEndedSessionCountsAsRunning() {
        let s = tsess([task("a", "shell", "running")], "ended")
        #expect(runningTasks(s).isEmpty)
        #expect(taskSummary(tsess([task("a", "shell", "running"), task("b", "shell", "done")], "ended")) == "1 unknown · 1 finished")
        #expect(elapsed(task("a", "shell", "running", start: 0), now: 60_000, sessionEnded: true) == nil)
        #expect(taskStateLabel(s.tasks![0], s) == "unknown")
        #expect(taskStateLabel(s.tasks![0], tsess(s.tasks)) == "running")
    }

    @Test func elapsedRunsToNowWhileRunningAndNeverGoesNegative() {
        #expect(elapsed(task("a", "shell", "running", start: 1000), now: 46_000) == "45s")
        #expect(elapsed(task("a", "shell", "done", start: 0, end: 185_000), now: 9e9) == "3m 05s")
        #expect(elapsed(task("a", "shell", "done", start: 0, end: 3_720_000), now: 0) == "1h 02m")
        #expect(elapsed(task("a", "shell", "running", start: 50_000), now: 10_000) == "0s")
        #expect(elapsed(task("a", "shell", "running"), now: 10_000) == nil)
        #expect(elapsed(task("a", "shell", "done", start: 5), now: 10_000) == nil)
    }
}

@Suite struct FolderPathTests {
    @Test func showsPathsUnderHomeWithTilde() {
        #expect(tildePath("/Users/u", home: "/Users/u") == "~")
        #expect(tildePath("/Users/u/src/a", home: "/Users/u/") == "~/src/a")
        #expect(tildePath("/Users/uu", home: "/Users/u") == "/Users/uu")
        #expect(tildePath("/tmp", home: "/") == "/tmp")
        #expect(tildePath("/tmp", home: nil) == "/tmp")
    }

    @Test func joinsAFolderAndAName() {
        #expect(joinPath("/", "tmp") == "/tmp")
        #expect(joinPath("/a", "b c") == "/a/b c")
    }

    @Test func splitsIntoCrumbs() {
        #expect(crumbs("/Users/u/src/a", home: "/Users/u") == [Crumb(label: "~", path: "/Users/u"), Crumb(label: "src", path: "/Users/u/src"), Crumb(label: "a", path: "/Users/u/src/a")])
        #expect(crumbs("/Users/u", home: "/Users/u") == [Crumb(label: "~", path: "/Users/u")])
        #expect(crumbs("/", home: "/Users/u") == [Crumb(label: "/", path: "/")])
        #expect(crumbs("/tmp/x", home: "/Users/u") == [Crumb(label: "/", path: "/"), Crumb(label: "tmp", path: "/tmp"), Crumb(label: "x", path: "/tmp/x")])
    }
}
