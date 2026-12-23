//! Settings → Remote: SplitGrid Remote for this window (crate::remote). Sign in / Sign out act at once (they are
//! not settings); the two switches and the relay address follow Settings' draft (Save applies them). All of it is
//! Lite-only (native-settings.json, `remote`), so it has a draft of its own rather than the app-settings one.
//! The switches are per environment; the relay address and the launch commands are one for the app (the launch
//! commands' defaults come from each window's panes).

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{card, ghost_button, toggle};
use crate::app::AppView;
use crate::remote::ConnStatus;
use crate::remote::launch;
use crate::theme::*;
use crate::ui::px;

/// Remote's staged changes (None: as saved).
#[derive(Default)]
pub struct RemoteDraft {
    pub stream: Option<bool>,
    pub control: Option<bool>,
    pub files: Option<bool>,
    pub relay_url: Option<String>,
    pub(crate) relay_input: Option<Entity<InputState>>,
    _relay_sub: Option<Subscription>,
    /// The launch commands: Some(None) puts them back to the defaults.
    pub launchers: Option<Option<Vec<String>>>,
    pub(crate) launchers_input: Option<Entity<InputState>>,
    _launchers_sub: Option<Subscription>,
}

impl RemoteDraft {
    pub fn len(&self) -> usize {
        [self.stream.is_some(), self.control.is_some(), self.files.is_some(), self.relay_url.is_some(), self.launchers.is_some()].iter().filter(|b| **b).count()
    }

    /// Drop the staged values (the field keeps its entity).
    pub fn clear(&mut self) {
        (self.stream, self.control, self.files, self.relay_url, self.launchers) = (None, None, None, None, None);
    }
}

/// The launch-commands field as typed, as it is saved: the defaults' list is "not set" (so it keeps following the
/// window's panes), anything else the list itself (empty: none).
fn launchers_value(text: &str, defaults: &[String]) -> Option<Vec<String>> {
    let typed = launch::parse_field(text);
    (typed != defaults).then_some(typed)
}

/// Stage `value`; one equal to the saved value leaves the draft (as `stage` does for app settings).
fn stage_value<T: PartialEq>(slot: &mut Option<T>, value: T, saved: &T) {
    *slot = (value != *saved).then_some(value);
}

impl AppView {
    fn remote_saved(&self) -> (bool, bool, String) {
        let cfg = self.store.settings().remote;
        let env = cfg.env(&self.env_id);
        (env.stream, env.control, cfg.relay_url)
    }

    fn remote_saved_files(&self) -> bool {
        self.store.settings().remote.env(&self.env_id).files
    }

    /// The saved launch commands (None: never set).
    fn launchers_saved(&self) -> Option<Vec<String>> {
        self.store.settings().remote.launchers
    }

    fn launchers_defaults(&self) -> Vec<String> {
        self.remote_default_launchers().into_iter().map(|l| l.cmd).collect()
    }

    /// The field's text for a list (None: the defaults).
    fn launchers_text(&self, list: Option<&[String]>) -> String {
        list.map_or_else(|| self.launchers_defaults(), <[String]>::to_vec).join(", ")
    }

    /// The relay and launch-commands fields: every edit is staged (Save applies it).
    pub(crate) fn ensure_relay_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.manager.remote.launchers_input.is_none() {
            let text = self.launchers_text(self.launchers_saved().as_deref());
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("ccc, claude, agy, codex").default_value(text));
            self.manager.remote._launchers_sub = Some(cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let value = launchers_value(&input.read(cx).value(), &this.launchers_defaults());
                let saved = this.launchers_saved();
                stage_value(&mut this.manager.remote.launchers, value, &saved);
                cx.notify();
            }));
            self.manager.remote.launchers_input = Some(input);
        }
        if self.manager.remote.relay_input.is_some() {
            return;
        }
        let saved = self.remote_saved().2;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("wss://remote.example.com").default_value(saved));
        self.manager.remote._relay_sub = Some(cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            let typed = input.read(cx).value().trim().to_string();
            let saved = this.remote_saved().2;
            stage_value(&mut this.manager.remote.relay_url, typed, &saved);
            cx.notify();
        }));
        self.manager.remote.relay_input = Some(input);
    }

    /// Save: write the staged values, then every window follows (crate::remote::bump).
    pub(super) fn save_remote_draft(&mut self) {
        let d = &mut self.manager.remote;
        if d.len() == 0 {
            return;
        }
        let (stream, control, files, url, launchers) = (d.stream.take(), d.control.take(), d.files.take(), d.relay_url.take(), d.launchers.take());
        let env = self.env_id.clone();
        let saved = self.store.update_remote(|r| {
            if let Some(u) = url {
                r.relay_url = u;
            }
            if let Some(l) = launchers {
                r.launchers = l;
            }
            let e = r.envs.entry(env).or_default();
            if let Some(s) = stream {
                e.stream = s;
            }
            if let Some(c) = control {
                e.control = c;
            }
            if let Some(f) = files {
                e.files = f;
            }
        });
        if let Err(e) = saved {
            log::error!("saving Remote settings: {e:#}");
        }
        crate::remote::bump();
    }

    /// Discard: the fields back to the saved address and launch commands.
    pub(super) fn discard_remote_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager.remote.clear();
        let saved = self.remote_saved().2;
        if let Some(input) = &self.manager.remote.relay_input {
            input.update(cx, |i, cx| i.set_value(saved, window, cx));
        }
        let text = self.launchers_text(self.launchers_saved().as_deref());
        if let Some(input) = &self.manager.remote.launchers_input {
            input.update(cx, |i, cx| i.set_value(text, window, cx));
        }
        // Their Change staged the saved values, which stage_value drops again.
        self.manager.remote.relay_url = None;
        self.manager.remote.launchers = None;
    }

    /// "Use the defaults": the field shows them, which stages "not set".
    fn launchers_to_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.launchers_text(None);
        if let Some(input) = &self.manager.remote.launchers_input {
            input.update(cx, |i, cx| i.set_value(text, window, cx));
        }
        let saved = self.launchers_saved();
        stage_value(&mut self.manager.remote.launchers, None, &saved);
        cx.notify();
    }

    pub(super) fn render_remote(&self, cx: &mut Context<Self>) -> AnyElement {
        let (saved_stream, saved_control, saved_url) = self.remote_saved();
        let d = &self.manager.remote;
        let stream = d.stream.unwrap_or(saved_stream);
        let control = d.control.unwrap_or(saved_control);
        let saved_files = self.remote_saved_files();
        let files = d.files.unwrap_or(saved_files);
        let url = d.relay_url.clone().unwrap_or(saved_url.clone());
        let r = &self.remote;
        let env_name = self.envs.iter().find(|e| e.id == self.env_id).map(|e| e.name.clone()).unwrap_or_else(|| self.env_id.clone());

        let line = |text: String, color: Rgba| div().mt(px(10.)).text_size(px(12.)).text_color(color).child(text);
        let mut account = card(
            "Account",
            Some("Each window signs in on its own, with a WorkOS account; the sign-in stays across restarts. The tokens are sealed with Lite's credential key in the data folder."),
        )
        .child(line(format!("This window: {env_name}"), TEXT_MUTED));
        let status = if !r.user_known {
            ("Reading the sign-in…".to_owned(), TEXT_MUTED)
        } else if let Some(u) = &r.user {
            (format!("Signed in as {}", u.display()), TEXT_PRIMARY)
        } else if r.login_pending() {
            ("Waiting for the sign-in in the browser…".to_owned(), TEXT_MUTED)
        } else {
            ("Not signed in".to_owned(), TEXT_MUTED)
        };
        account = account.child(line(status.0, status.1)).when_some(r.login_error.clone(), |c, e| c.child(line(e, ACCENT_YELLOW)));
        let buttons = div().mt(px(12.)).flex().gap(px(8.));
        let buttons = if r.user.is_some() {
            buttons.child(ghost_button("remote-sign-out", "Sign out").on_click(cx.listener(|this, _, _, cx| this.remote_sign_out(cx))))
        } else if r.login_pending() {
            buttons
                .child(ghost_button("remote-sign-in", "Open the browser again").on_click(cx.listener(|this, _, _, cx| this.remote_sign_in(cx))))
                .child(ghost_button("remote-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| this.remote_cancel_sign_in(cx))))
        } else {
            buttons.child(ghost_button("remote-sign-in", "Sign in").on_click(cx.listener(|this, _, _, cx| this.remote_sign_in(cx))))
        };
        account = account.child(buttons);

        let streaming = card(
            "Streaming",
            Some("Sends this window's AI-agent sessions (Claude Code, Antigravity, Codex in its terminals) to the relay: their state and conversation. Nothing else in the window is sent."),
        )
        .child(div().mt(px(14.)).child(toggle(
            "remote-stream",
            "Stream this window's agents",
            None,
            stream,
            false,
            move |this, on, cx| {
                stage_value(&mut this.manager.remote.stream, on, &saved_stream);
                cx.notify();
            },
            cx,
        )))
        .child(div().mt(px(14.)).child(toggle(
            "remote-control",
            "Allow control from the web",
            Some("Lets the web page type a prompt into an agent's pane and submit it, or press Esc to interrupt it."),
            control,
            false,
            move |this, on, cx| {
                stage_value(&mut this.manager.remote.control, on, &saved_control);
                cx.notify();
            },
            cx,
        )))
        .child(div().mt(px(14.)).child(toggle(
            "remote-files",
            "Let the phone open files the agents name",
            Some("Images, audio, video, PDF and office documents (up to 100 MB) whose path an agent wrote in a streamed session are sent to the phone when it asks. Nothing else on this Mac is read."),
            files,
            false,
            move |this, on, cx| {
                stage_value(&mut this.manager.remote.files, on, &saved_files);
                cx.notify();
            },
            cx,
        )));

        let conn = match (&r.status, crate::remote::client::producer_url(&url).is_some(), stream, r.user.is_some()) {
            (_, false, _, _) if url.trim().is_empty() => ("Not set: nothing is streamed.".to_owned(), TEXT_MUTED),
            (_, false, _, _) => ("Not a relay address (wss://…).".to_owned(), ACCENT_YELLOW),
            (ConnStatus::Connected, ..) => ("Connected".to_owned(), ACCENT_GREEN),
            (ConnStatus::Connecting, ..) => ("Connecting…".to_owned(), TEXT_MUTED),
            (ConnStatus::Retrying(why), ..) => (format!("Not connected: {why}. Retrying…"), ACCENT_YELLOW),
            (ConnStatus::Off, _, false, _) => ("Off: streaming is off for this window.".to_owned(), TEXT_MUTED),
            (ConnStatus::Off, _, true, false) => ("Off: sign in first.".to_owned(), TEXT_MUTED),
            (ConnStatus::Off, ..) => ("Off".to_owned(), TEXT_MUTED),
        };
        let relay = card("Relay", Some("The SplitGrid Remote server, for every window."))
            .child(div().mt(px(12.)).children(d.relay_input.as_ref().map(Input::new)))
            .child(line(conn.0, conn.1));

        // What the web may start in a new pane: as staged, else as saved (None: the defaults).
        let list = d.launchers.clone().unwrap_or_else(|| self.launchers_saved());
        let effective = launch::launchers(list.as_deref(), &self.saved_launchers());
        let sent = if effective.is_empty() {
            ("None: the web page can't start agents in this window.".to_owned(), TEXT_MUTED)
        } else {
            let names: Vec<String> = effective
                .iter()
                .map(|l| match &l.agent {
                    Some(a) if *a != l.cmd => format!("{} ({a})", l.cmd),
                    _ => l.cmd.clone(),
                })
                .collect();
            (format!("Offered: {}", names.join(", ")), TEXT_MUTED)
        };
        let ignored = launch::invalid(list.as_deref().unwrap_or_default());
        let launchers = card(
            "Launch commands",
            Some("With control allowed, the web page can open a terminal in a workspace and run one of these there, as typed: commas between them, one word each, no arguments. By default: the wrappers this window's agents were started with, then claude, agy and codex."),
        )
        .child(div().mt(px(12.)).children(d.launchers_input.as_ref().map(Input::new)))
        .child(line(sent.0, sent.1))
        .when(!ignored.is_empty(), |c| c.child(line(format!("Ignored (not one word): {}", ignored.join(", ")), ACCENT_YELLOW)))
        .when(list.is_some(), |c| {
            c.child(
                div()
                    .mt(px(12.))
                    .child(
                        ghost_button("remote-launchers-default", "Use the defaults")
                            .on_click(cx.listener(|this, _, window, cx| this.launchers_to_defaults(window, cx))),
                    ),
            )
        });

        div()
            .id("settings-remote")
            .size_full()
            .overflow_y_scroll()
            .bg(bg_primary())
            .p(px(20.))
            .child(account)
            .child(streaming)
            .child(relay)
            .child(launchers)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{launchers_value, stage_value};

    #[test]
    fn a_value_back_to_its_saved_one_leaves_the_draft() {
        let mut slot = None;
        stage_value(&mut slot, true, &false);
        assert_eq!(slot, Some(true));
        stage_value(&mut slot, false, &false);
        assert_eq!(slot, None);
        let mut url = None;
        stage_value(&mut url, "wss://a".to_owned(), &String::new());
        assert_eq!(url.as_deref(), Some("wss://a"));
    }

    #[test]
    fn the_defaults_typed_back_mean_not_set() {
        let defaults: Vec<String> = ["ccc", "claude", "agy", "codex"].map(String::from).to_vec();
        assert_eq!(launchers_value("ccc, claude,agy , codex", &defaults), None);
        assert_eq!(launchers_value("ccc, claude", &defaults), Some(vec!["ccc".to_owned(), "claude".to_owned()]));
        assert_eq!(launchers_value("  ", &defaults), Some(vec![]), "emptied: none");
        let mut slot = None;
        stage_value(&mut slot, launchers_value("claude", &defaults), &None);
        assert_eq!(slot, Some(Some(vec!["claude".to_owned()])));
        stage_value(&mut slot, launchers_value("ccc, claude, agy, codex", &defaults), &None);
        assert_eq!(slot, None, "back to the saved \"not set\"");
    }
}
