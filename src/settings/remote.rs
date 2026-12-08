//! Settings → Remote: SplitGrid Remote for this window (crate::remote). Sign in / Sign out act at once (they are
//! not settings); the two switches and the relay address follow Settings' draft (Save applies them). All of it is
//! Lite-only (native-settings.json, `remote`), so it has a draft of its own rather than the app-settings one.
//! The switches are per environment; the relay address is one for the app.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{card, ghost_button, toggle};
use crate::app::AppView;
use crate::remote::ConnStatus;
use crate::theme::*;
use crate::ui::px;

/// Remote's staged changes (None: as saved).
#[derive(Default)]
pub struct RemoteDraft {
    pub stream: Option<bool>,
    pub control: Option<bool>,
    pub relay_url: Option<String>,
    pub(crate) relay_input: Option<Entity<InputState>>,
    _relay_sub: Option<Subscription>,
}

impl RemoteDraft {
    pub fn len(&self) -> usize {
        [self.stream.is_some(), self.control.is_some(), self.relay_url.is_some()].iter().filter(|b| **b).count()
    }

    /// Drop the staged values (the field keeps its entity).
    pub fn clear(&mut self) {
        (self.stream, self.control, self.relay_url) = (None, None, None);
    }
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

    /// The relay field: every edit is staged (Save applies it).
    pub(crate) fn ensure_relay_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let (stream, control, url) = (d.stream.take(), d.control.take(), d.relay_url.take());
        let env = self.env_id.clone();
        let saved = self.store.update_remote(|r| {
            if let Some(u) = url {
                r.relay_url = u;
            }
            let e = r.envs.entry(env).or_default();
            if let Some(s) = stream {
                e.stream = s;
            }
            if let Some(c) = control {
                e.control = c;
            }
        });
        if let Err(e) = saved {
            log::error!("saving Remote settings: {e:#}");
        }
        crate::remote::bump();
    }

    /// Discard: the field back to the saved address.
    pub(super) fn discard_remote_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager.remote.clear();
        let saved = self.remote_saved().2;
        if let Some(input) = &self.manager.remote.relay_input {
            input.update(cx, |i, cx| i.set_value(saved, window, cx));
        }
        // Its Change staged the saved value, which stage_value drops again.
        self.manager.remote.relay_url = None;
    }

    pub(super) fn render_remote(&self, cx: &mut Context<Self>) -> AnyElement {
        let (saved_stream, saved_control, saved_url) = self.remote_saved();
        let d = &self.manager.remote;
        let stream = d.stream.unwrap_or(saved_stream);
        let control = d.control.unwrap_or(saved_control);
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

        div().id("settings-remote").size_full().overflow_y_scroll().bg(bg_primary()).p(px(20.)).child(account).child(streaming).child(relay).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::stage_value;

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
}
