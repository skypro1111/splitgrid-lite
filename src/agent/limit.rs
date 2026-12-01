//! Auto-continue after Claude Code's usage limit (Settings → Agent integrations).
//!
//! When Claude hits its 5-hour limit, the turn ends with a StopFailure hook:
//! `error: "rate_limit"`, and the message it shows ("You've hit your session
//! limit · resets 11:40pm (Europe/Kiev)") as `last_assistant_message`. With
//! the setting on, `continue` is typed into that terminal a minute after the
//! reset (AppView::on_limit_hook): from the hook, not from what is on screen,
//! so output that merely quotes such a message never sets it off.
//!
//! Only a clock time is read (a weekly limit says a date, "resets Dec 2,
//! 3pm", and is left alone; a passing 429 says none), in this Mac's time
//! zone, which is the one Claude prints.

use std::sync::LazyLock;

use chrono::{Duration, NaiveDateTime, NaiveTime};
use regex::Regex;
use serde_json::Value;

pub const SETTING: &str = "agentAutoContinue";
/// What is typed once the limit has reset.
pub const MESSAGE: &str = "continue";
/// Waited past the reset time, so the first request isn't refused again.
const MARGIN: Duration = Duration::seconds(60);
/// A limit window: a reset is never further ahead than this from when it was printed.
const WINDOW: Duration = Duration::hours(5);

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\bhit your\b.*?\blimit\b|\busage limit reached\b).*?\bresets?\s+(?:at\s+)?(\d{1,2})(?::(\d{2}))?\s*(?:([ap])\.?m\b)?").unwrap()
});

/// The clock time Claude's limit message says it resets at.
pub fn reset_time(message: &str) -> Option<NaiveTime> {
    message.lines().find_map(|line| {
        let c = LIMIT.captures(line)?;
        let hour: u32 = c[1].parse().ok()?;
        let minute: u32 = c.get(2).map_or(Some(0), |m| m.as_str().parse().ok())?;
        let hour = match c.get(3).map(|m| m.as_str().to_ascii_lowercase()) {
            Some(ap) if (1..=12).contains(&hour) => hour % 12 + if ap == "p" { 12 } else { 0 },
            Some(_) => return None,
            // No am/pm: only a 24-hour "23:40" is a time ("resets 2 things" isn't).
            None if c.get(2).is_some() => hour,
            None => return None,
        };
        NaiveTime::from_hms_opt(hour, minute, 0)
    })
}

/// The reset a hook reports: a StopFailure for the usage limit whose message
/// names a clock time.
pub fn from_hook(payload: &Value) -> Option<NaiveTime> {
    let get = |k: &str| payload.get(k).and_then(Value::as_str);
    if get("hook_event_name") != Some("StopFailure") || get("error") != Some("rate_limit") {
        return None;
    }
    ["last_assistant_message", "error_details"].into_iter().filter_map(get).find_map(reset_time)
}

/// Whether a reset due at `due` is still to be answered, `answered` being the
/// last one this terminal got `continue` for (forgotten after a limit window).
/// Claude still limited after a `continue` reports the same reset again,
/// whose time has passed: answering it would type `continue` over and over.
pub fn worth_waiting(answered: Option<NaiveDateTime>, due: NaiveDateTime, now: NaiveDateTime) -> bool {
    answered.filter(|a| now < *a + WINDOW).is_none_or(|a| due > a)
}

/// Whether a hook means the wait is over: the user went on (or cleared, or
/// quit) before the limit reset. Notifications and the like don't count.
pub fn ends_wait(payload: &Value) -> bool {
    matches!(payload.get("hook_event_name").and_then(Value::as_str), Some("UserPromptSubmit" | "SessionStart" | "SessionEnd"))
}

/// When to type `continue` for a message seen at `now`: the reset time's
/// occurrence no more than a limit window ahead (so one already passed, if
/// the message was printed before now), plus a margin.
pub fn due(now: NaiveDateTime, resets: NaiveTime) -> NaiveDateTime {
    let mut at = now.date().and_time(resets);
    if at > now + WINDOW {
        at -= Duration::days(1);
    } else if at <= now + WINDOW - Duration::days(1) {
        at += Duration::days(1);
    }
    at + MARGIN
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    fn time(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn reads_the_reset_time_of_claudes_limit_messages() {
        let msg = "You've hit your 5-hour limit · resets 11:40pm (Europe/Kiev)\n/usage-credits to request more usage from your admin.";
        assert_eq!(reset_time(msg), Some(time(23, 40)));
        assert_eq!(reset_time("Claude usage limit reached. Your limit will reset at 3pm (Europe/Kiev)."), Some(time(15, 0)));
        assert_eq!(reset_time("You've hit your session limit · resets 12am"), Some(time(0, 0)));
        assert_eq!(reset_time("You've hit your 5-hour limit · resets 12:15pm"), Some(time(12, 15)));
        assert_eq!(reset_time("You've hit your limit · resets 23:05"), Some(time(23, 5)));
    }

    #[test]
    fn leaves_alone_what_is_not_a_clock_reset() {
        assert_eq!(reset_time("You've hit your weekly limit · resets Dec 2, 3pm"), None);
        assert_eq!(reset_time("You've hit your limit, it resets 2 times a day"), None);
        assert_eq!(reset_time("You've hit your limit · resets 13pm"), None);
        assert_eq!(reset_time("It resets at 3pm"), None);
        assert_eq!(reset_time("the 5-hour limit resets at 3pm for everyone"), None);
    }

    #[test]
    fn only_a_usage_limit_stop_failure_sets_a_wait() {
        let hook = |event: &str, error: &str, msg: &str| json!({ "hook_event_name": event, "error": error, "last_assistant_message": msg });
        let msg = "You've hit your session limit · resets 11:40pm (Europe/Kiev)";
        assert_eq!(from_hook(&hook("StopFailure", "rate_limit", msg)), Some(time(23, 40)));
        // A passing 429 names no time; other failures and a plain Stop are not limits.
        assert_eq!(from_hook(&hook("StopFailure", "rate_limit", "Rate limited, retrying")), None);
        assert_eq!(from_hook(&hook("StopFailure", "overloaded", msg)), None);
        assert_eq!(from_hook(&hook("Stop", "", msg)), None, "an agent quoting the message");
        assert!(ends_wait(&json!({ "hook_event_name": "UserPromptSubmit" })));
        assert!(!ends_wait(&json!({ "hook_event_name": "Notification" })));
    }

    #[test]
    fn a_reset_is_answered_once() {
        let due = at("2026-11-28 23:41");
        assert!(worth_waiting(None, due, at("2026-11-28 20:00")));
        // Still limited after the `continue`: the same reset, now past, comes again.
        assert!(!worth_waiting(Some(due), due, at("2026-11-28 23:42")));
        // The next window's limit is answered.
        assert!(worth_waiting(Some(due), at("2026-11-29 04:41"), at("2026-11-29 00:10")));
        // A day later the old answer is forgotten.
        assert!(worth_waiting(Some(due), due + Duration::days(1), at("2026-11-29 23:00")));
    }

    #[test]
    fn the_reset_is_the_next_one_unless_it_just_passed() {
        assert_eq!(due(at("2026-11-28 20:10"), time(23, 40)), at("2026-11-28 23:41"));
        // Past midnight.
        assert_eq!(due(at("2026-11-28 22:00"), time(1, 30)), at("2026-11-29 01:31"));
        // Seen after it reset: due now, not tomorrow.
        assert_eq!(due(at("2026-11-28 23:50"), time(23, 40)), at("2026-11-28 23:41"));
        assert_eq!(due(at("2026-11-29 00:20"), time(23, 40)), at("2026-11-28 23:41"));
    }
}
