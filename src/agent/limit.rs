//! Auto-continue after Claude Code's usage limit (Settings → Agent integrations).
//!
//! When Claude hits its 5-hour limit it stops with "You've hit your 5-hour
//! limit · resets 11:40pm (Europe/Kiev)" and waits for the user. With the
//! setting on, a terminal whose foreground job is `claude` and whose latest
//! output is that message gets `continue` typed into it once the reset time
//! has passed: once per message, never while the message isn't on screen.
//!
//! Only a clock time is read (a weekly limit says a date, "resets Dec 2,
//! 3pm", and is left alone), in this Mac's time zone, which is the one Claude
//! prints.

use std::sync::LazyLock;

use chrono::{Duration, NaiveDateTime, NaiveTime};
use regex::Regex;

pub const SETTING: &str = "agentAutoContinue";
/// What is typed once the limit has reset.
pub const MESSAGE: &str = "continue";
/// Waited past the reset time, so the first request isn't refused again.
const MARGIN: Duration = Duration::seconds(60);
/// A limit window: a reset is never further ahead than this from when it was printed.
const WINDOW: Duration = Duration::hours(5);
/// How far up from the bottom of the screen the message counts as the latest output
/// (Claude's prompt box, status line and teammate list sit below it).
const BOTTOM_ROWS: usize = 24;

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\bhit your\b.*?\blimit\b|\busage limit reached\b).*?\bresets?\s+(?:at\s+)?(\d{1,2})(?::(\d{2}))?\s*(?:([ap])\.?m\b)?").unwrap()
});

/// A limit message on screen: its row's text and the clock time it resets at.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub line: String,
    pub resets: NaiveTime,
}

/// The lowest limit message among the bottom rows of the screen.
pub fn find(rows: &[String]) -> Option<Found> {
    let rows: Vec<&String> = rows.iter().filter(|r| !r.trim().is_empty()).collect();
    rows.iter().rev().take(BOTTOM_ROWS).find_map(|row| {
        let c = LIMIT.captures(row)?;
        let hour: u32 = c[1].parse().ok()?;
        let minute: u32 = c.get(2).map_or(Some(0), |m| m.as_str().parse().ok())?;
        let hour = match c.get(3).map(|m| m.as_str().to_ascii_lowercase()) {
            Some(ap) if (1..=12).contains(&hour) => hour % 12 + if ap == "p" { 12 } else { 0 },
            Some(_) => return None,
            // No am/pm: only a 24-hour "23:40" is a time ("resets 2 things" isn't).
            None if c.get(2).is_some() => hour,
            None => return None,
        };
        Some(Found { line: row.trim().to_owned(), resets: NaiveTime::from_hms_opt(hour, minute, 0)? })
    })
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

/// One terminal's limit message, from when it was first seen. A done one is
/// kept for a limit window even if the message goes from the screen for a
/// moment (a redraw, a tool in the foreground), so it isn't answered twice.
#[derive(Clone, Debug, PartialEq)]
pub struct Watch {
    pub line: String,
    pub due: NaiveDateTime,
    pub done: bool,
}

impl Watch {
    /// Worth keeping when its terminal no longer shows the message.
    pub fn keep_unseen(&self, now: NaiveDateTime) -> bool {
        self.done && now < self.due + WINDOW
    }

    /// Follow what is on screen now; true when `continue` should be typed.
    /// `idle`: the agent isn't mid-turn (the user may have continued it already).
    pub fn step(watch: &mut Option<Watch>, found: Found, now: NaiveDateTime, idle: bool) -> bool {
        if watch.as_ref().is_none_or(|w| w.line != found.line) {
            *watch = Some(Watch { line: found.line, due: due(now, found.resets), done: false });
        }
        let w = watch.as_mut().expect("set above");
        if w.done || now < w.due || !idle {
            return false;
        }
        w.done = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    fn time(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn reads_the_reset_time_of_claudes_limit_messages() {
        let screen = rows(
            "▶ Next: agent ns-code-worker (T-3.1536 P1-2) · live: 1 background job\n\n\
             Message from @ns-code-worker (ctrl+o to expand)\n\
             ⎿ You've hit your 5-hour limit · resets 11:40pm (Europe/Kiev)\n\
               /usage-credits to request more usage from your admin.\n\n\
             > \n",
        );
        let found = find(&screen).unwrap();
        assert_eq!(found.resets, time(23, 40));
        assert!(found.line.starts_with("⎿ You've hit your 5-hour limit"));

        assert_eq!(find(&rows("Claude usage limit reached. Your limit will reset at 3pm (Europe/Kiev).")).unwrap().resets, time(15, 0));
        assert_eq!(find(&rows("You've hit your session limit · resets 12am")).unwrap().resets, time(0, 0));
        assert_eq!(find(&rows("You've hit your 5-hour limit · resets 12:15pm")).unwrap().resets, time(12, 15));
        assert_eq!(find(&rows("You've hit your limit · resets 23:05")).unwrap().resets, time(23, 5));
    }

    #[test]
    fn leaves_alone_what_is_not_a_clock_reset() {
        assert_eq!(find(&rows("You've hit your weekly limit · resets Dec 2, 3pm")), None);
        assert_eq!(find(&rows("You've hit your limit, it resets 2 times a day")), None);
        assert_eq!(find(&rows("You've hit your limit · resets 13pm")), None);
        assert_eq!(find(&rows("It resets at 3pm")), None);
        // Prose about limits, not Claude's message.
        assert_eq!(find(&rows("the 5-hour limit resets at 3pm for everyone")), None);
        // Scrolled far up: older output, not where Claude stopped.
        let mut screen = rows("You've hit your 5-hour limit · resets 11:40pm");
        screen.extend((0..BOTTOM_ROWS).map(|i| format!("later output {i}")));
        assert_eq!(find(&screen), None);
    }

    #[test]
    fn the_reset_is_the_next_one_unless_it_just_passed() {
        assert_eq!(due(at("2026-11-28 20:10"), time(23, 40)), at("2026-11-28 23:41"));
        // Past midnight.
        assert_eq!(due(at("2026-11-28 22:00"), time(1, 30)), at("2026-11-29 01:31"));
        // Seen after it reset (the app was closed): due now, not tomorrow.
        assert_eq!(due(at("2026-11-28 23:50"), time(23, 40)), at("2026-11-28 23:41"));
        assert_eq!(due(at("2026-11-29 00:20"), time(23, 40)), at("2026-11-28 23:41"));
    }

    #[test]
    fn types_once_per_message_after_it_resets() {
        let found = || Found { line: "You've hit your 5-hour limit · resets 11:40pm".into(), resets: time(23, 40) };
        let mut w = None;
        assert!(!Watch::step(&mut w, found(), at("2026-11-28 20:00"), true));
        assert!(!Watch::step(&mut w, found(), at("2026-11-28 23:40"), true));
        // Working already (the user continued it): wait.
        assert!(!Watch::step(&mut w, found(), at("2026-11-28 23:41"), false));
        assert!(Watch::step(&mut w, found(), at("2026-11-28 23:42"), true));
        assert!(!Watch::step(&mut w, found(), at("2026-11-28 23:45"), true));
        // Still limited: Claude prints a new message, which is waited for anew.
        let again = Found { line: "You've hit your 5-hour limit · resets 4:40am".into(), resets: time(4, 40) };
        assert!(!Watch::step(&mut w, again.clone(), at("2026-11-28 23:46"), true));
        assert!(Watch::step(&mut w, again, at("2026-11-29 04:41"), true));
    }
}
