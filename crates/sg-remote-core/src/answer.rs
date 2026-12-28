use crate::json_util::js_trim;
use crate::protocol::{Answer, Pending, Question};

/// Maximum UTF-8 bytes of an `answer`'s free text ("Type something else").
pub const MAX_OTHER_BYTES: u32 = 2048;
/// Lite types one digit per option, and "Other" is the digit after the last option.
pub const MAX_OPTIONS: u32 = 9;

/// One question's state in the form: picked option numbers (1-based) and, for single choice, "Other" text.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct QuestionForm {
    pub picks: Vec<i32>,
    /// Single choice only: "Other…" is selected (picks are empty).
    pub other: bool,
    pub other_text: String,
}

#[uniffi::export]
pub fn empty_form(count: u32) -> Vec<QuestionForm> {
    vec![QuestionForm::default(); count as usize]
}

#[uniffi::export]
pub fn can_type_other(question: Question) -> bool {
    can_type_other_ref(&question)
}

pub(crate) fn can_type_other_ref(question: &Question) -> bool {
    !question.multi && (question.options.len() as u32) < MAX_OPTIONS
}

/// Whether this pending can be answered from here: Lite sent a `key`, and every option is reachable by a digit.
#[uniffi::export]
pub fn answerable(pending: Pending) -> bool {
    if pending.key().is_none() {
        return false;
    }
    match &pending {
        Pending::Permission { .. } => true,
        Pending::Question { questions, .. } => {
            !questions.is_empty()
                && questions
                    .iter()
                    .all(|q| (q.options.len() as u32) <= MAX_OPTIONS && (!q.options.is_empty() || can_type_other_ref(q)))
        }
    }
}

#[uniffi::export]
pub fn utf8_bytes(s: String) -> u32 {
    s.len() as u32
}

/// Picks an option: single choice replaces the pick (and leaves "Other"), multi choice toggles it in sorted order.
#[uniffi::export]
pub fn toggle_question_option(question: Question, mut form: QuestionForm, option: i32) -> QuestionForm {
    if question.multi {
        if let Some(pos) = form.picks.iter().position(|&p| p == option) {
            form.picks.remove(pos);
        } else {
            form.picks.push(option);
            form.picks.sort_unstable();
        }
    } else {
        form.picks = vec![option];
        form.other = false;
    }
    form
}

#[uniffi::export]
pub fn choose_other(mut form: QuestionForm) -> QuestionForm {
    form.picks.clear();
    form.other = true;
    form
}

#[uniffi::export]
pub fn is_question_answered(question: Question, form: QuestionForm) -> bool {
    is_answered_ref(&question, &form)
}

pub(crate) fn is_answered_ref(question: &Question, form: &QuestionForm) -> bool {
    if question.multi {
        return !form.picks.is_empty();
    }
    if form.other {
        return can_type_other_ref(question) && !js_trim(&form.other_text).is_empty() && (form.other_text.len() as u32) <= MAX_OTHER_BYTES;
    }
    form.picks.len() == 1
}

/// The `answers` of an `answer` command, or `None` while some question is unanswered.
#[uniffi::export]
pub fn build_answers(questions: Vec<Question>, form: Vec<QuestionForm>) -> Option<Vec<Answer>> {
    if questions.is_empty() || form.len() != questions.len() {
        return None;
    }
    if !questions.iter().zip(form.iter()).all(|(q, f)| is_answered_ref(q, f)) {
        return None;
    }
    Some(
        questions
            .iter()
            .zip(form.iter())
            .map(|(q, f)| {
                if !q.multi && f.other {
                    Answer {
                        picks: Vec::new(),
                        other: Some(js_trim(&f.other_text).to_string()),
                    }
                } else {
                    Answer {
                        picks: f.picks.clone(),
                        other: None,
                    }
                }
            })
            .collect(),
    )
}

/// Readable words for a command error; Lite's codes (`stale_pending`, …) may carry detail after them.
#[uniffi::export]
pub fn cmd_error_text(error: Option<String>) -> String {
    cmd_error_text_ref(error.as_deref())
}

pub(crate) fn cmd_error_text_ref(error: Option<&str>) -> String {
    let e = js_trim(error.unwrap_or(""));
    if e.is_empty() {
        return "The window refused it.".to_string();
    }
    const TABLE: &[(&str, &str)] = &[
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
            "This session no longer runs in its pane (the agent exited or switched to another session). Open the pane's current session.",
        ),
        ("pane_gone", "Its pane was closed in SplitGrid Lite."),
        ("control_disabled", "Control is off for this window (Settings → Remote in SplitGrid Lite)."),
        ("unknown_session", "The window no longer shows this session."),
    ];
    for &(code, text) in TABLE {
        if e.starts_with(code) {
            return text.to_string();
        }
    }
    let has_end = e.chars().last().is_some_and(|c| matches!(c, '.' | '!' | '?'));
    let mut chars = e.chars();
    let mut out = String::with_capacity(e.len() + 1);
    if let Some(first) = chars.next() {
        for uc in first.to_uppercase() {
            out.push(uc);
        }
        out.push_str(chars.as_str());
    }
    if !has_end {
        out.push('.');
    }
    out
}
