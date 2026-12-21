import Foundation

// Answering a Claude Code dialog (PROTOCOL.md, `permission` and `answer`): the form's state, the `answers` it turns
// into, and readable words for the errors Lite sends back. A port of remote/lib/answer.ts.

/// Most bytes of an `answer`'s free text ("Type something else").
public let maxOtherBytes = 2048
/// Lite types one digit per option, and "Other" is the digit after the last option.
public let maxOptions = 9

/// One question's state in the form: picked option numbers (1-based) and, for single choice, "Other" text.
public struct QuestionForm: Sendable, Equatable {
    public var picks: [Int] = []
    /// Single choice only: "Other…" is selected (the picks are then empty).
    public var other = false
    public var otherText = ""
    public init(picks: [Int] = [], other: Bool = false, otherText: String = "") {
        self.picks = picks
        self.other = other
        self.otherText = otherText
    }
}

public func emptyForm(_ n: Int) -> [QuestionForm] { Array(repeating: QuestionForm(), count: n) }

public func canTypeOther(_ q: Question) -> Bool { !q.multi && q.options.count < maxOptions }

/// Whether this pending can be answered from here: Lite sent a `key` (Claude Code's, Antigravity's questions), and every option reachable by a digit.
public func answerable(_ p: Pending) -> Bool {
    guard p.key != nil else { return false }
    switch p {
    case .permission: return true
    case .question(_, let qs):
        return !qs.isEmpty && qs.allSatisfy { $0.options.count <= maxOptions && (!$0.options.isEmpty || canTypeOther($0)) }
    }
}

public func utf8Bytes(_ s: String) -> Int { s.utf8.count }

/// Picks an option: single choice replaces the pick (and leaves "Other"), multi choice toggles it.
public func toggle(_ q: Question, _ f: QuestionForm, _ n: Int) -> QuestionForm {
    var f = f
    if q.multi {
        f.picks = f.picks.contains(n) ? f.picks.filter { $0 != n } : (f.picks + [n]).sorted()
    } else {
        f.picks = [n]
        f.other = false
    }
    return f
}

public func chooseOther(_ f: QuestionForm) -> QuestionForm {
    var f = f
    f.picks = []
    f.other = true
    return f
}

public func isAnswered(_ q: Question, _ f: QuestionForm) -> Bool {
    if q.multi { return !f.picks.isEmpty }
    if f.other { return canTypeOther(q) && !jsTrim(f.otherText).isEmpty && utf8Bytes(f.otherText) <= maxOtherBytes }
    return f.picks.count == 1
}

/// The `answers` of an `answer` command, or nil while some question is unanswered.
public func buildAnswers(_ questions: [Question], _ form: [QuestionForm]) -> [Answer]? {
    guard !questions.isEmpty, form.count == questions.count else { return nil }
    guard zip(questions, form).allSatisfy({ isAnswered($0, $1) }) else { return nil }
    return zip(questions, form).map { q, f in
        (!q.multi && f.other) ? Answer(picks: [], other: jsTrim(f.otherText)) : Answer(picks: f.picks)
    }
}

/// Readable words for a command error; Lite's codes (`stale_pending`, …) may carry detail after them.
public func cmdErrorText(_ error: String?) -> String {
    let e = jsTrim(error ?? "")
    if e.isEmpty { return "The window refused it." }
    let table: [(String, String)] = [
        ("stale_pending", "The question changed or was already answered. Check the current one and try again."),
        ("bad_answer", "That answer doesn't fit the question (an option number is out of range). Pick again."),
        ("unsupported_agent", "Answering from here works only for Claude Code sessions."),
        ("unknown_launcher", "The window no longer offers this launcher. Check Settings → Remote in SplitGrid Lite."),
        ("unknown_workspace", "This workspace is no longer open in the window."),
        ("bad_folder", "That folder doesn't exist or can't be read."),
        ("bad_name", "The name must be 1 to 100 characters."),
        ("unknown_pane", "This pane is no longer open in the window."),
        (
            "session_ended",
            "This session no longer runs in its pane (the agent exited or switched to another session). Open the pane's current session."
        ),
        ("pane_gone", "Its pane was closed in SplitGrid Lite."),
        ("control_disabled", "Control is off for this window (Settings → Remote in SplitGrid Lite)."),
        ("unknown_session", "The window no longer shows this session."),
    ]
    for (code, text) in table where e.hasPrefix(code) { return text }
    let end = e.last.map { ".!?".contains($0) } ?? false
    return e.prefix(1).uppercased() + e.dropFirst() + (end ? "" : ".")
}

/// JavaScript's `String.prototype.trim`.
func jsTrim(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }
