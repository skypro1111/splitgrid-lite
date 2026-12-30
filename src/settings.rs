//! Settings (SettingsModal in the Electron app): General, Skills (Lite's own,
//! settings/skills.rs), and the SSH connection manager (SSHConnectionManager) — groups, test, edit, duplicate, delete.
//!
//! General holds every Electron setting this app acts on, stored in the shared
//! `app-settings.json` as patches (keys this app doesn't know are kept). Left
//! out because Lite has no such feature (yet): the background colour, the
//! terminal renderer and Windows shell, the Claude Code pane, and the Fast
//! chat and Account tabs. Browser-extension control has its own module
//! (settings/chrome.rs). Workspace history acts
//! through its service rather than as a plain switch (settings/history.rs).

mod appearance;
mod chrome;
mod history;
mod plugins;
mod ptyd;
mod remote;
mod skills;
mod updates;

use std::collections::{HashMap, HashSet};

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
// Zoom-aware: scales with the whole-window UI zoom (crate::ui).
use crate::ui::px;

use crate::app::AppView;
use crate::app_settings::{self as prefs, Hotkey};
use crate::model::connections::{AuthMethod, SavedConnection};
use crate::model::workspace::new_id;
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Skills,
    Ssh,
    Plugins,
    Remote,
}

/// What a group header's inline field is doing.
#[derive(Clone, PartialEq)]
enum GroupEdit {
    New,
    Rename(String),
}

#[derive(Default)]
pub struct ManagerState {
    /// Last Test result per connection: Ok, or the error.
    tested: HashMap<String, Result<(), String>>,
    testing: HashSet<String>,
    confirm_delete: Option<String>,
    confirm_ungroup: Option<String>,
    group_edit: Option<GroupEdit>,
    group_input: Option<Entity<InputState>>,
    _group_sub: Option<Subscription>,
    error: Option<String>,
    /// App-settings edits not saved yet: Save applies them, closing drops them.
    /// `null` removes a key, as in patch_app_settings.
    pub(crate) draft: prefs::Settings,

    // General's controls with state of their own.
    volume: Option<Entity<SliderState>>,
    _volume_sub: Option<Subscription>,
    sound_menu: bool,
    /// Windows Default Terminal: cached WSL distro list and dropdown open state.
    wsl_distros: Option<Vec<String>>,
    wsl_distro_menu: bool,
    /// The focus-mode shortcut recorder is waiting for a chord.
    pub(crate) recording: bool,
    hotkey_hint: Option<&'static str>,
    _recorder: Option<Subscription>,
    /// Agent integrations → the user's resume command for Claude.
    resume_command: Option<Entity<InputState>>,
    _resume_command_sub: Option<Subscription>,
    /// Settings → Workspace history's own state.
    pub(crate) history: history::HistoryUi,
    /// Settings → Appearance's colour field and font selects.
    pub(crate) appearance: appearance::AppearanceUi,
    /// Settings → Plugins: switches not saved yet (plugin id → on). Lite-only, so kept apart from `draft`,
    /// whose keys go to the shared app-settings.json.
    pub(crate) plugins_draft: std::collections::BTreeMap<String, bool>,
    /// Agent integrations → browser control: the pairing code and the status tick.
    pub(crate) chrome: chrome::ChromeUi,
    /// Settings → Remote: its staged switches and relay address (Lite-only, like `plugins_draft`).
    pub(crate) remote: remote::RemoteDraft,
    /// Focus the Settings modal on the next frame (set on open / after inner modal closes).
    pub(crate) settings_focus_pending: bool,
    /// Showing the Save / Discard / Cancel confirmation before closing with unsaved changes.
    confirm_close: bool,
}

impl ManagerState {
    pub(crate) fn with_focus_pending(focus: bool) -> Self {
        Self { settings_focus_pending: focus, ..Default::default() }
    }
}

// ── General ──────────────────────────────────────────────────────────────────

/// A settings card (settings-ui's Card): title, description, then its controls.
pub(crate) fn card(title: &'static str, desc: Option<&'static str>) -> Div {
    div()
        .mb(px(14.))
        .p(px(18.))
        .rounded(px(12.))
        .border_1()
        .border_color(border())
        .bg(bg_surface())
        .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(TEXT_PRIMARY).child(title))
        .when_some(desc, |d, desc| d.child(div().mt(px(5.)).text_size(px(12.)).line_height(px(18.)).text_color(TEXT_MUTED).child(desc)))
}

/// A labelled switch (settings-ui's Toggle): 40×23 track, 18px knob.
pub(crate) fn toggle(
    key: &'static str,
    label: &'static str,
    desc: Option<&'static str>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(&mut AppView, bool, &mut Context<AppView>) + 'static,
    cx: &mut Context<AppView>,
) -> Div {
    toggle_owned(key.into(), label.into(), desc.map(SharedString::from), checked, disabled, on_change, cx)
}

/// [`toggle`] with texts made at run time (a plugin's name and description).
pub(crate) fn toggle_owned(
    key: SharedString,
    label: SharedString,
    desc: Option<SharedString>,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(&mut AppView, bool, &mut Context<AppView>) + 'static,
    cx: &mut Context<AppView>,
) -> Div {
    let switch = div()
        .id(SharedString::from(format!("toggle-{key}")))
        .relative()
        .w(px(40.))
        .h(px(23.))
        .mt(px(1.))
        .flex_none()
        .rounded(px(12.))
        .bg(if checked { ACCENT } else { border() })
        .when(!disabled, |d| d.cursor_pointer())
        .child(
            div()
                .absolute()
                .top(px(2.5))
                .left(px(if checked { 19.5 } else { 2.5 }))
                .size(px(18.))
                .rounded_full()
                .bg(hex(0xffffff))
                .shadow(vec![BoxShadow { color: c(hexa(0, 0.35)), offset: point(px(0.), px(1.)), blur_radius: px(3.), spread_radius: px(0.), inset: false }]),
        )
        .when(!disabled, |d| d.on_click(cx.listener(move |this, _, _, cx| on_change(this, !checked, cx))));
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .when(disabled, |d| d.opacity(0.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT_PRIMARY).child(label))
                .when_some(desc, |d, desc| d.child(div().mt(px(4.)).text_size(px(11.)).line_height(px(17.)).text_color(TEXT_MUTED).child(desc))),
        )
        .child(switch)
}

/// Save some switches of the shared app settings.
fn set(this: &mut AppView, patch: &[(&str, bool)], cx: &mut Context<AppView>) {
    let patch: Vec<(&str, serde_json::Value)> = patch.iter().map(|(k, v)| (*k, (*v).into())).collect();
    set_values(this, &patch, cx);
}

/// Stage some keys of the shared app settings; Settings → Save applies them.
fn set_values(this: &mut AppView, patch: &[(&str, serde_json::Value)], cx: &mut Context<AppView>) {
    let saved = this.store.app_settings();
    stage(&mut this.manager.draft, &saved, patch);
    cx.notify();
}

/// Put `patch` in the draft, dropping the keys it sets back to their saved value.
fn stage(draft: &mut prefs::Settings, saved: &prefs::Settings, patch: &[(&str, serde_json::Value)]) {
    for (k, v) in patch {
        let same = match saved.get(*k) {
            Some(s) => s == v,
            None => v.is_null(),
        };
        if same {
            draft.remove(*k);
        } else {
            draft.insert((*k).to_owned(), v.clone());
        }
    }
}

/// The saved settings with the draft over them: what Settings shows.
fn overlay(mut all: prefs::Settings, draft: &prefs::Settings) -> prefs::Settings {
    for (k, v) in draft {
        if v.is_null() {
            all.remove(k);
        } else {
            all.insert(k.clone(), v.clone());
        }
    }
    all
}

/// Save some keys of the shared app settings, then act on them at once (as
/// the Electron app's app-settings:save does).
fn apply_settings(this: &mut AppView, patch: &[(&str, serde_json::Value)], cx: &mut Context<AppView>) {
    if let Err(e) = this.store.patch_app_settings(patch) {
        log::error!("saving settings: {e:#}");
    }
    let changed = |k: &str| patch.iter().any(|(p, _)| *p == k);
    // Agent integrations install or remove the hooks and skills.
    // Off the main thread; then redraw, so Settings → Skills shows what is installed now.
    if crate::agent::install::SWITCH_KEYS.iter().any(|k| changed(k)) {
        let installer = crate::agent::install::Installer::new(this.store.dir());
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(async move { installer.apply() }).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
    // A new background or font: every view reads it at once.
    if appearance::KEYS.iter().any(|k| changed(k)) {
        let all = this.store.app_settings();
        this.follow_appearance(&all, cx);
    }
    if let Some((_, v)) = patch.iter().find(|(k, _)| *k == "terminalMouseScroll") {
        let home = std::env::home_dir().unwrap_or_default();
        prefs::apply_terminal_mouse_config(&home, v.as_bool().unwrap_or(false));
    }
    // Turned on: ask for permission now (a no-op once the user has answered).
    if patch.iter().any(|(k, v)| *k == "systemNotifications" && v.as_bool() == Some(true)) {
        crate::agent::notify::request_authorization();
    }
    if let Some((_, v)) = patch.iter().find(|(k, _)| *k == "muteAll") {
        let muted = v.as_bool().unwrap_or(false);
        if let Some(cfg) = &this.agent {
            let _ = cfg.notify_prefs();
        }
        this.remote_send_mute_all(muted);
        let env = this.env_id.clone();
        cx.defer(move |cx| crate::windows::sync_local_mute_all(&env, muted, cx));
    }
    if changed("focusModeHotkey") {
        prefs::apply_focus_hotkey(&this.store.app_settings(), cx);
    }
    let turned_on = |key: &str| patch.iter().any(|(k, v)| *k == key && v.as_bool() == Some(true));
    if turned_on(crate::ptyd::SETTING) {
        crate::ptyd::install_in_background();
    }
    if turned_on(crate::ptyd::MENU_SETTING) {
        std::thread::spawn(crate::ptyd::ensure_menu);
    }
    cx.notify();
}

/// A form row (settings-ui's Row): a 130px label, then the controls.
fn row(label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .mb(px(12.))
        .child(div().w(px(130.)).flex_none().text_size(px(12.)).text_color(TEXT_PRIMARY).child(label))
}

/// The saved resume-command template, or "" (automatic).
fn resume_template(all: &prefs::Settings) -> String {
    all.get(crate::agent::resume::RESUME_SETTING).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned()
}

/// settings-ui's Hint.
fn hint(text: &'static str) -> Div {
    div().mt(px(-4.)).mb(px(10.)).text_size(px(11.)).line_height(px(16.5)).text_color(TEXT_MUTED).child(text)
}

/// A bordered control box (settings-ui's controlStyle).
fn control(id: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(11.))
        .py(px(8.))
        .rounded(px(9.))
        .bg(bg_primary())
        .border_1()
        .border_color(if active { ACCENT } else { border() })
        .when(active, |d| d.shadow(vec![BoxShadow { color: c(hexa(0x228df2, 0.16)), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(3.), inset: false }]))
        .text_size(px(12.))
        .cursor_pointer()
}

fn ghost_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.))
        .py(px(8.))
        .rounded(px(9.))
        .border_1()
        .border_color(border())
        .bg(bg_primary())
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TEXT_PRIMARY)
        .cursor_pointer()
        .hover(|d| d.bg(bg_hover()))
        .child(label)
}

impl AppView {
    /// The General tab: the settings this app acts on, stored with the Electron app's.
    fn render_general(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let all = self.settings_view();
        let on = |k: &str| all.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
        // What is applied now, for the parts that act at once (history's install).
        let saved_integrations = self.store.app_settings().get("agentIntegrations").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let mute = on("muteAll");
        let system = all.get("systemNotifications").and_then(serde_json::Value::as_bool) != Some(false);
        // The user may turn ours off (or back on) in System Settings at any time.
        crate::agent::notify::refresh_status_throttled();
        let waiting = all.get("notifyOnWaiting").and_then(serde_json::Value::as_bool) != Some(false);
        let (integrations, terminal, long_running) = (on("agentIntegrations"), on("agentTerminalControl"), on("agentLongRunningInPanes"));
        let (sql, sql_write, sftp, sftp_write) = (on("agentSqlControl"), on("agentSqlWrite"), on("agentSftpControl"), on("agentSftpWrite"));
        #[cfg(feature = "exp-whiteboard")]
        let whiteboard = on(crate::agent::whiteboard_cmd::SETTING);
        let nested = |d: Div| div().ml(px(22.)).mt(px(14.)).child(d);
        let sound = prefs::default_sound(&all);
        let volume = prefs::default_volume(&all);
        let mouse_scroll = on("terminalMouseScroll");
        let hyperlinks = on(crate::terminal::HYPERLINKS_SETTING);
        let auto_continue = on(crate::agent::limit::SETTING);
        let hotkey = Hotkey::focus_mode(&all);
        let recording = self.manager.recording;

        let notifications = card(
            "Notifications",
            Some("Play a sound when an agent finishes (Done) or stops to wait for you in a background workspace or while the window is unfocused."),
        )
        .child(div().mt(px(14.)).child(toggle("mute", "Mute all notifications", None, mute, false, |t, v, cx| set(t, &[("muteAll", v)], cx), cx)))
        .child(
            div()
                .mt(px(14.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(toggle(
                    "system",
                    "System notifications",
                    Some("While SplitGrid is in the background, also show an OS notification. Clicking it opens that workspace and terminal. The OS may ask for permission the first time, and can turn them off in its notification settings."),
                    system,
                    mute,
                    |t, v, cx| set(t, &[("systemNotifications", v)], cx),
                    cx,
                ))
                .when(system && !mute && crate::agent::notify::denied(), |d| {
                    d.child(
                        div()
                            .ml(px(22.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().flex_1().text_size(px(11.)).line_height(px(16.5)).text_color(ACCENT_RED).child("Notifications are off for SplitGrid Lite in System Settings."))
                            .child(ghost_button("notify-settings", "Open System Settings").on_click(|_, _, cx| cx.open_url(crate::agent::notify::SETTINGS_URL))),
                    )
                })
                .child(toggle(
                    "waiting",
                    "Notify when an agent is waiting",
                    Some("Also notify when an agent pauses for a permission decision or a question, not only when it is Done."),
                    waiting,
                    mute,
                    |t, v, cx| set(t, &[("notifyOnWaiting", v)], cx),
                    cx,
                )),
        )
        .child(
            div()
                .mt(px(14.))
                .when(mute, |d| d.opacity(0.5))
                .child(
                    row("Default sound")
                        .child(self.sound_picker(&sound, cx))
                        .child(ghost_button("sound-test", "▶ Test").on_click(move |_, _, _| prefs::play(&sound, volume))),
                )
                .child(
                    row("Default volume")
                        .child(div().flex_1().max_w(px(220.)).when_some(self.manager.volume.as_ref(), |d, v| d.child(Slider::new(v))))
                        .child(div().w(px(38.)).text_right().text_size(px(12.)).text_color(TEXT_MUTED).child(format!("{}%", (volume * 100.).round()))),
                ),
        );

        let terminal_card = card("Terminal", None)
            .when(cfg!(target_os = "windows"), |d| d.child(self.windows_shell_picker(cx)))
            .child(div().mt(px(14.)).child(toggle(
                "mouse-scroll",
                "Mouse wheel scroll in tmux / screen",
                Some("Enables mouse mode in your local ~/.tmux.conf and ~/.screenrc so the wheel scrolls their scrollback. Trade-off: text selection then goes through tmux/screen — hold Shift to select natively. Only affects this machine (not remote tmux over SSH); reopen tmux or run “tmux source-file ~/.tmux.conf” to apply to running sessions."),
                mouse_scroll,
                false,
                |t, v, cx| set(t, &[("terminalMouseScroll", v)], cx),
                cx,
            )))
            .child(div().mt(px(14.)).child(toggle(
                "hyperlinks",
                "Ask programs for clickable links",
                Some("Sets FORCE_HYPERLINK=1 in new terminals, so Claude Code and other CLIs print file paths and URLs as links that ⌘-click opens (plain paths and URLs open without it). Trade-off: CLIs that honour it add link codes even when their output goes to a file or a pipe, so “tool > out.txt” can save escape codes into the file. Applies to terminals opened after saving."),
                hyperlinks,
                false,
                |t, v, cx| set(t, &[(crate::terminal::HYPERLINKS_SETTING, v)], cx),
                cx,
            )));

        let shortcuts = card("Shortcuts", None)
            .child(
                div().mt(px(14.)).child(
                    row("Focus mode").child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                control("hotkey-focus", recording)
                                    .min_w(px(140.))
                                    .font_family("Menlo")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if recording { TEXT_MUTED } else { TEXT_PRIMARY })
                                    .child(if recording { "Press keys… (Esc)".to_owned() } else { hotkey.label() })
                                    .on_click(cx.listener(|this, _, _, cx| if this.manager.recording { this.stop_recording(cx) } else { this.start_recording(cx) })),
                            )
                            .when(!recording && hotkey != Hotkey::default_focus_mode(), |d| {
                                d.child(
                                    ghost_button("hotkey-reset", "Reset")
                                        .text_color(TEXT_MUTED)
                                        .on_click(cx.listener(|this, _, _, cx| set_values(this, &[("focusModeHotkey", serde_json::Value::Null)], cx))),
                                )
                            })
                            .when_some(self.manager.hotkey_hint, |d, h| d.child(div().text_size(px(11.)).text_color(ACCENT_RED).child(h))),
                    ),
                ),
            )
            .child(hint("Toggle a single container to full-screen focus (and back). Works over terminals, editors and browser panes."));

        let agents = card("Agent integrations", None)
            .child(div().mt(px(14.)).child(toggle(
                "integrations",
                "Enable agent integrations",
                Some("When on, splitgrid installs the sg-browser skill and Claude/Codex lifecycle hooks into your global ~/.claude & ~/.codex (and inside WSL distros), and injects SPLITGRID_* env into new terminals so agents can report activity and drive the browser pane. Off by default — nothing is installed or injected until you turn this on. Turning it off uninstalls the host hooks & skill; env changes apply to newly opened terminals."),
                integrations,
                false,
                |t, v, cx| set(t, &[("agentIntegrations", v)], cx),
                cx,
            )))
            .child(nested(
                div().child(toggle(
                    "terminal",
                    "Terminal control",
                    Some("Also install the sg-terminal skill and inject SPLITGRID_TERMINAL_* env, letting an agent list, read and drive the other terminals in its workspace (run commands, send keys, Ctrl-C). Scoped to the agent's own workspace. Writing into a sibling shell runs arbitrary commands, so it's a separate opt-in — off by default."),
                    integrations && terminal,
                    !integrations,
                    |t, v, cx| set(t, &[("agentTerminalControl", v)], cx),
                    cx,
                ))
                .child(nested(toggle(
                    "long-running",
                    "Long-running processes in panes",
                    Some("Off (default): simple background jobs such as a dev server or a watcher stay background jobs of the agent, and a pane opens only when you ask to see one. On: agents start every dev server, watcher and log tail in a small tray pane at the bottom of their zone, where you can watch and stop it. SSH always opens in its own pane. Applies to agents started after the change."),
                    long_running,
                    !integrations || !terminal,
                    |t, v, cx| set(t, &[("agentLongRunningInPanes", v)], cx),
                    cx,
                ))),
            ))
            .child(nested(
                div().child(toggle(
                    "sql",
                    "Allow agents to query SQL (read-only)",
                    Some("Inject SPLITGRID_SQL_* env, letting an agent run read-only queries, inspect schema and export results against the SQL component in its workspace. Off by default."),
                    integrations && sql,
                    !integrations,
                    |t, v, cx| if v { set(t, &[("agentSqlControl", true)], cx) } else { set(t, &[("agentSqlControl", false), ("agentSqlWrite", false)], cx) },
                    cx,
                ))
                .child(nested(toggle(
                    "sql-write",
                    "Allow agents to modify data / run DDL (write)",
                    Some("Also permit writes, data modification and schema changes (INSERT/UPDATE/DELETE, DDL). Off by default — leave off to keep agents read-only."),
                    integrations && sql && sql_write,
                    !integrations || !sql,
                    |t, v, cx| set(t, &[("agentSqlWrite", v)], cx),
                    cx,
                ))),
            ))
            .child(nested(
                div().child(toggle(
                    "sftp",
                    "Allow agents to transfer files over SFTP (read-only)",
                    Some("Install the sg-sftp skill and inject SPLITGRID_SFTP_* env, letting an agent list and download files from its workspace's remote hosts — its sync targets and the hosts of its SSH panes. Local paths stay inside the workspace directory. Off by default."),
                    integrations && sftp,
                    !integrations,
                    |t, v, cx| if v { set(t, &[("agentSftpControl", true)], cx) } else { set(t, &[("agentSftpControl", false), ("agentSftpWrite", false)], cx) },
                    cx,
                ))
                .child(nested(toggle(
                    "sftp-write",
                    "Allow agents to upload / change remote files (write)",
                    Some("Also permit uploads, workspace sync and remote mkdir/rename/delete. Without this an agent can only look and download. Off by default."),
                    integrations && sftp && sftp_write,
                    !integrations || !sftp,
                    |t, v, cx| set(t, &[("agentSftpWrite", v)], cx),
                    cx,
                ))),
            ));
        #[cfg(feature = "exp-whiteboard")]
        let agents = agents.child(nested(toggle(
            "whiteboard",
            "Allow agents to draw on the whiteboard",
            Some("Install the sg-whiteboard skill and inject SPLITGRID_WHITEBOARD_* env, letting an agent read, add, change, lay out and export the elements of its workspace's whiteboard, opening one in its zone if there is none. Off by default."),
            integrations && whiteboard,
            !integrations,
            |t, v, cx| set(t, &[(crate::agent::whiteboard_cmd::SETTING, v)], cx),
            cx,
        )));
        let agents = agents
            .child(nested(self.render_chrome(integrations, cx)))
            .when_some(self.manager.resume_command.as_ref(), |d, input| {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                d.child(
                    nested(
                        div()
                            .child(
                                row("Resume command").child(
                                    div()
                                        .flex_1()
                                        .max_w(px(360.))
                                        .px(px(9.))
                                        .py(px(5.))
                                        .rounded(px(8.))
                                        .bg(bg_primary())
                                        .border_1()
                                        .border_color(if focused { ACCENT } else { border() })
                                        .font_family("Menlo")
                                        .text_size(px(12.))
                                        .child(Input::new(input).appearance(false).small()),
                                ),
                            )
                            .child(hint("What a terminal's “↻ Resume claude” button types, {id} standing for the session. Empty: the command the agent was started with — a wrapper such as an alias or shell function (ccc) is learnt from the line typed at the prompt, otherwise claude --resume {id}. The wrapper must pass its arguments on to claude.")),
                    ),
                )
            })
            .child(nested(toggle(
                "auto-continue",
                "Auto-continue after the 5-hour limit resets",
                Some("When Claude Code stops at its usage limit (“You've hit your session limit · resets 11:40pm”), type “continue” into its terminal a minute after that time, unless you went on yourself first. Told by Claude's StopFailure hook, so it needs agent integrations; the weekly limit (which resets on a date) is left alone. A draft left in Claude's prompt gets “continue” appended. Off by default."),
                integrations && auto_continue,
                !integrations,
                |t, v, cx| set(t, &[(crate::agent::limit::SETTING, v)], cx),
                cx,
            )));

        div()
            .id("settings-general")
            .size_full()
            .overflow_y_scroll()
            .bg(bg_primary())
            .p(px(20.))
            .child(
                // A readable column in a window-wide Settings.
                div()
                    .w_full()
                    .max_w(px(MAX_COLUMN))
                    .mx_auto()
                    .child(self.render_appearance(window, cx))
                    .child(notifications)
                    .child(terminal_card)
                    .child(self.render_ptyd(cx))
                    .child(shortcuts)
                    .child(agents)
                    // Acts immediately (consent → download): historyEnabled is saved once the install succeeded.
                    .child(self.render_history(saved_integrations, cx))
                    .child(self.render_updates(cx)),
            )
            .into_any_element()
    }

    /// The default-sound select (settings-ui's PSelect): the current sound, and its menu below.
    fn sound_picker(&self, current: &str, cx: &mut Context<Self>) -> Div {
        let open = self.manager.sound_menu;
        let options: Vec<(&'static str, &'static str)> = prefs::SOUNDS.iter().copied().chain([(prefs::SILENT_SOUND_ID, "Silent")]).collect();
        let menu = div()
            .id("sound-menu")
            .mt(px(4.))
            .min_w(px(170.))
            .py(px(4.))
            .flex()
            .flex_col()
            .bg(bg_surface())
            .border_1()
            .border_color(border())
            .rounded(px(9.))
            .shadow(vec![BoxShadow { color: c(hexa(0, 0.45)), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false }])
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.manager.sound_menu = false;
                cx.notify();
            }))
            .children(options.into_iter().map(|(id, label)| {
                let selected = id == current;
                div()
                    .id(SharedString::from(format!("sound-{id}")))
                    .mx(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .map(|d| if selected { d.bg(hexa(0x228df2, 0.14)).text_color(ACCENT) } else { d.text_color(TEXT_PRIMARY).hover(|d| d.bg(bg_hover())) })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.manager.sound_menu = false;
                        set_values(this, &[("defaultSoundId", id.into())], cx);
                    }))
            }));
        div()
            .flex()
            .flex_col()
            .child(
                control("sound-select", open)
                    .min_w(px(170.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .text_color(TEXT_PRIMARY)
                    .child(prefs::sound_label(current))
                    .child(div().text_color(TEXT_MUTED).text_size(px(10.)).child("▾"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.manager.sound_menu = !this.manager.sound_menu;
                        cx.notify();
                    })),
            )
            .when(open, |d| d.child(deferred(anchored().child(menu)).with_priority(2)))
    }

    /// Windows only: Default Terminal picker (`PowerShell`, `CMD`, `WSL (bash)`) + WSL distro dropdown.
    fn windows_shell_picker(&self, cx: &mut Context<Self>) -> Div {
        use crate::model::store::WindowsTerminalShell;
        let native = self.store.settings();
        let current = native.windows_terminal_shell;
        let current_distro = native.windows_wsl_distro.clone();
        let distros = self.manager.wsl_distros.clone().unwrap_or_default();
        let distro_open = self.manager.wsl_distro_menu;

        let choices = [WindowsTerminalShell::PowerShell, WindowsTerminalShell::Cmd, WindowsTerminalShell::Wsl];
        let buttons = div().flex().items_center().gap(px(8.)).children(choices.into_iter().map(|shell| {
            let active = shell == current;
            let distro_keep = current_distro.clone();
            control(
                match shell {
                    WindowsTerminalShell::PowerShell => "win-shell-powershell",
                    WindowsTerminalShell::Cmd => "win-shell-cmd",
                    WindowsTerminalShell::Wsl => "win-shell-wsl",
                },
                active,
            )
            .text_color(if active { ACCENT } else { TEXT_PRIMARY })
            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
            .child(shell.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.store.save_windows_terminal_shell(shell, distro_keep.clone());
                if shell == WindowsTerminalShell::Wsl && this.manager.wsl_distros.is_none() {
                    this.manager.wsl_distros = Some(crate::terminal::shell::list_wsl_distros());
                }
                cx.notify();
            }))
        }));

        let distro_label = current_distro.as_deref().unwrap_or("Default distro").to_owned();
        let distro_menu = div()
            .id("wsl-distro-menu")
            .mt(px(4.))
            .min_w(px(190.))
            .py(px(4.))
            .flex()
            .flex_col()
            .bg(bg_surface())
            .border_1()
            .border_color(border())
            .rounded(px(9.))
            .shadow(vec![BoxShadow { color: c(hexa(0, 0.45)), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false }])
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.manager.wsl_distro_menu = false;
                cx.notify();
            }))
            .child({
                let selected = current_distro.is_none();
                div()
                    .id("wsl-distro-default")
                    .mx(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .map(|d| if selected { d.bg(hexa(0x228df2, 0.14)).text_color(ACCENT) } else { d.text_color(TEXT_PRIMARY).hover(|d| d.bg(bg_hover())) })
                    .child("Default distro")
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.manager.wsl_distro_menu = false;
                        let _ = this.store.save_windows_terminal_shell(WindowsTerminalShell::Wsl, None);
                        cx.notify();
                    }))
            })
            .children(distros.into_iter().map(|name| {
                let selected = current_distro.as_deref() == Some(name.as_str());
                let chosen = name.clone();
                div()
                    .id(SharedString::from(format!("wsl-distro-{name}")))
                    .mx(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .map(|d| if selected { d.bg(hexa(0x228df2, 0.14)).text_color(ACCENT) } else { d.text_color(TEXT_PRIMARY).hover(|d| d.bg(bg_hover())) })
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.manager.wsl_distro_menu = false;
                        let _ = this.store.save_windows_terminal_shell(WindowsTerminalShell::Wsl, Some(chosen.clone()));
                        cx.notify();
                    }))
            }));

        div()
            .mt(px(14.))
            .child(row("Default terminal").child(buttons))
            .when(current == WindowsTerminalShell::Wsl, |d| {
                d.child(
                    row("WSL distro")
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    control("wsl-distro-select", distro_open)
                                        .min_w(px(190.))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.))
                                        .text_color(TEXT_PRIMARY)
                                        .child(distro_label)
                                        .child(div().text_color(TEXT_MUTED).text_size(px(10.)).child("▾"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.manager.wsl_distros.is_none() {
                                                this.manager.wsl_distros = Some(crate::terminal::shell::list_wsl_distros());
                                            }
                                            this.manager.wsl_distro_menu = !this.manager.wsl_distro_menu;
                                            cx.notify();
                                        })),
                                )
                                .when(distro_open, |d| d.child(deferred(anchored().child(distro_menu)).with_priority(2))),
                        )
                        .child(ghost_button("wsl-distro-refresh", "Refresh").on_click(cx.listener(|this, _, _, cx| {
                            this.manager.wsl_distros = Some(crate::terminal::shell::list_wsl_distros());
                            cx.notify();
                        }))),
                )
            })
            .child(hint("PowerShell prefers pwsh.exe (PowerShell 7) when installed and falls back to powershell.exe. Applies to newly opened terminals."))
    }

    /// General's stateful controls, made when the Settings window opens.
    fn ensure_settings_controls(&mut self, cx: &mut Context<Self>) {
        self.ensure_chrome_poll(cx);
        if self.manager.volume.is_some() {
            return;
        }
        let value = prefs::default_volume(&self.store.app_settings());
        let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.05).default_value(value));
        self.manager._volume_sub = Some(cx.subscribe(&slider, |this, _, ev: &SliderEvent, cx| {
            let SliderEvent::Change(v) = ev else { return };
            let v = ((v.start() * 100.).round() / 100.) as f64;
            if (v - prefs::default_volume(&this.settings_view()) as f64).abs() > 0.001 {
                set_values(this, &[("defaultVolume", v.into())], cx);
            }
        }));
        self.manager.volume = Some(slider);
    }

    /// The resume-command field: every edit is staged like a toggle (Save applies it).
    pub(crate) fn ensure_resume_command_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.manager.resume_command.is_some() {
            return;
        }
        let saved = resume_template(&self.settings_view());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Automatic, e.g. ccc --resume {id}").default_value(saved));
        self.manager._resume_command_sub = Some(cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            let typed = input.read(cx).value().trim().to_string();
            let value = if typed.is_empty() { serde_json::Value::Null } else { typed.into() };
            set_values(this, &[(crate::agent::resume::RESUME_SETTING, value)], cx);
        }));
        self.manager.resume_command = Some(input);
    }

    /// Bring the controls with state of their own in line with settings saved elsewhere.
    pub(crate) fn sync_settings_controls(&mut self, all: &prefs::Settings, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.manager.resume_command {
            let t = resume_template(all);
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            if !focused && input.read(cx).value().as_ref() != t {
                input.update(cx, |i, cx| i.set_value(t, window, cx));
            }
        }
        if let Some(slider) = &self.manager.volume {
            let v = prefs::default_volume(all);
            slider.update(cx, |s, cx| {
                if (s.value().start() - v).abs() > 0.001 {
                    s.set_value(v, window, cx);
                }
            });
        }
    }

    /// Record the next chord as the focus-mode shortcut (settings-ui's HotkeyRecorder).
    fn start_recording(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        // Ahead of every key binding, so the chord being recorded doesn't fire.
        let sub = cx.intercept_keystrokes(move |ev, _, cx| {
            let k = ev.keystroke.clone();
            if this.update(cx, |this, cx| this.record_hotkey(&k, cx)).is_ok() {
                cx.stop_propagation();
            }
        });
        self.manager.recording = true;
        self.manager.hotkey_hint = None;
        self.manager._recorder = Some(sub);
        cx.notify();
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        self.manager.recording = false;
        // Not dropped from inside its own callback.
        let sub = self.manager._recorder.take();
        cx.defer(move |_| drop(sub));
        cx.notify();
    }

    fn record_hotkey(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        if !self.manager.recording {
            return;
        }
        let bare = !(k.modifiers.platform || k.modifiers.control || k.modifiers.alt || k.modifiers.shift);
        if k.key == "escape" && bare {
            self.stop_recording(cx);
            return;
        }
        if matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
            return;
        }
        match Hotkey::from_keystroke(k) {
            Some(h) => {
                self.stop_recording(cx);
                set_values(self, &[("focusModeHotkey", h.to_value())], cx);
            }
            None => {
                self.manager.hotkey_hint = Some("Add a modifier (⌘ / ⌃ / ⌥).");
                cx.notify();
            }
        }
    }
}

fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(7.))
        .py(px(2.))
        .rounded(px(4.))
        .bg(bg_hover())
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|d| d.opacity(0.85))
        .child(label.into())
}

fn header_button(id: &'static str, label: &'static str, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(14.))
        .py(px(6.))
        .rounded(px(5.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|d| d.opacity(0.85))
        .map(|d| if primary { d.bg(ACCENT).text_color(bg_primary()) } else { d.bg(bg_hover()).text_color(TEXT_PRIMARY) })
        .child(label)
}

/// macOS close traffic light red (matches pane headers in `src/grid.rs`).
const LIGHT_RED: Rgba = hex(0xff5f57);

/// The widest General gets: its cards stay a readable column in a wide window.
const MAX_COLUMN: f32 = 980.;

/// What pressing Escape inside Settings should do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EscapeAction {
    /// Leave Escape for an inner capture (SSH connection editor or hotkey recorder).
    PassThrough,
    DismissConfirmClose,
    CloseSoundMenu,
    CloseWslMenu,
    CancelGroupEdit,
    PromptDiscard,
    Close,
}

fn decide_settings_escape(
    editor_open: bool,
    recording: bool,
    confirm_close: bool,
    sound_menu: bool,
    wsl_distro_menu: bool,
    group_edit: bool,
    dirty: usize,
) -> EscapeAction {
    if editor_open || recording {
        EscapeAction::PassThrough
    } else if confirm_close {
        EscapeAction::DismissConfirmClose
    } else if sound_menu {
        EscapeAction::CloseSoundMenu
    } else if wsl_distro_menu {
        EscapeAction::CloseWslMenu
    } else if group_edit {
        EscapeAction::CancelGroupEdit
    } else if dirty > 0 {
        EscapeAction::PromptDiscard
    } else {
        EscapeAction::Close
    }
}

impl AppView {
    /// Number of staged changes across General, Plugins, and Remote.
    pub(crate) fn settings_dirty_count(&self) -> usize {
        self.manager.draft.len() + self.manager.plugins_draft.len() + self.manager.remote.len()
    }

    /// The app settings as Settings shows them: saved, with the unsaved draft over them.
    pub(crate) fn settings_view(&self) -> prefs::Settings {
        overlay(self.store.app_settings(), &self.manager.draft)
    }

    /// Apply the draft: save it and act on it, as each switch used to at once.
    fn save_settings_draft(&mut self, cx: &mut Context<Self>) {
        self.manager.confirm_close = false;
        // Plugin switches: Lite-only settings, saved by the registry.
        for (id, on) in std::mem::take(&mut self.manager.plugins_draft) {
            crate::plugin::set_enabled(&id, on, cx);
        }
        // Remote: Lite-only too; every window follows on its next poll, this one now.
        if self.manager.remote.len() > 0 {
            self.save_remote_draft();
            self.remote_sync(cx);
            cx.notify();
        }
        let draft = std::mem::take(&mut self.manager.draft);
        if draft.is_empty() {
            return;
        }
        let patch: Vec<(&str, serde_json::Value)> = draft.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        apply_settings(self, &patch, cx);
    }

    /// Drop the draft and put the controls with state of their own back to what is saved.
    fn discard_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager.confirm_close = false;
        self.manager.draft.clear();
        self.manager.plugins_draft.clear();
        self.discard_remote_draft(window, cx);
        self.manager.appearance.bad_color = false;
        let all = self.store.app_settings();
        self.sync_settings_controls(&all, window, cx);
        self.sync_appearance_controls(&all, window, cx);
        // Even while focused, so a later blur doesn't stage the dropped colour again.
        if let Some(input) = &self.manager.appearance.color {
            let c = crate::background::from_settings(&all);
            input.update(cx, |i, cx| i.set_value(c, window, cx));
        }
        if let Some(input) = &self.manager.resume_command {
            let t = resume_template(&all);
            // Its Change stages the saved value, which stage() drops again.
            input.update(cx, |i, cx| i.set_value(t, window, cx));
        }
        cx.notify();
    }

    pub(crate) fn open_settings(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        // Settings → Plugins lists what is in the plugins folder now.
        crate::plugin::rediscover(cx);
        self.settings_tab = Some(tab);
        self.manager.confirm_close = false;
        self.manager.settings_focus_pending = true;
        self.ensure_settings_controls(cx);
        cx.notify();
    }

    fn request_close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_dirty_count() > 0 {
            self.manager.confirm_close = true;
            cx.notify();
        } else {
            self.close_settings(cx);
        }
    }

    pub(crate) fn handle_settings_escape(&mut self, cx: &mut Context<Self>) -> bool {
        match decide_settings_escape(
            self.editor.is_some(),
            self.manager.recording,
            self.manager.confirm_close,
            self.manager.sound_menu,
            self.manager.wsl_distro_menu,
            self.manager.group_edit.is_some(),
            self.settings_dirty_count(),
        ) {
            EscapeAction::PassThrough => false,
            EscapeAction::DismissConfirmClose => {
                self.manager.confirm_close = false;
                cx.notify();
                true
            }
            EscapeAction::CloseSoundMenu => {
                self.manager.sound_menu = false;
                cx.notify();
                true
            }
            EscapeAction::CloseWslMenu => {
                self.manager.wsl_distro_menu = false;
                cx.notify();
                true
            }
            EscapeAction::CancelGroupEdit => {
                self.manager.group_edit = None;
                self.manager.group_input = None;
                self.manager._group_sub = None;
                cx.notify();
                true
            }
            EscapeAction::PromptDiscard => {
                self.manager.confirm_close = true;
                cx.notify();
                true
            }
            EscapeAction::Close => {
                self.close_settings(cx);
                true
            }
        }
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_tab = None;
        self.manager = ManagerState::default();
        self.focus_pending_now();
        cx.notify();
    }

    // ── Manager actions ─────────────────────────────────────────────────────

    fn test_connection(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(conn) = self.connections.lock().unwrap().get(&id).cloned() else { return };
        let params = self.ssh_params(&conn);
        let check = self.host_key_checker_for(&conn);
        self.manager.testing.insert(id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::ssh::test(params, check).await;
            let _ = this.update(cx, |this, cx| {
                this.manager.testing.remove(&id);
                this.manager.tested.insert(id, result);
                cx.notify();
            });
        })
        .detach();
    }

    fn duplicate_connection(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut store = self.connections.lock().unwrap();
        let Some(ix) = store.connections.iter().position(|c| c.id == id) else { return };
        let mut copy = store.connections[ix].clone();
        copy.id = new_id("conn");
        copy.label = format!("{} (copy)", copy.label);
        let copy_id = copy.id.clone();
        store.connections.insert(ix + 1, copy);
        let saved = store.save();
        drop(store);
        match saved {
            Ok(()) => self.open_editor(Some(copy_id), None, window, cx),
            Err(_) => self.manager.error = Some("Failed to duplicate".into()),
        }
        cx.notify();
    }

    fn start_group_edit(&mut self, edit: GroupEdit, window: &mut Window, cx: &mut Context<Self>) {
        let (value, placeholder) = match &edit {
            GroupEdit::New => (String::new(), "New group name"),
            GroupEdit::Rename(name) => (name.clone(), "Group name"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value));
        input.update(cx, |i, cx| i.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let name = input.read(cx).value().trim().to_string();
                this.commit_group_edit(name, cx);
            }
        });
        self.manager.group_edit = Some(edit);
        self.manager.group_input = Some(input);
        self.manager._group_sub = Some(sub);
        cx.notify();
    }

    fn commit_group_edit(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(edit) = self.manager.group_edit.take() else { return };
        self.manager.group_input = None;
        if !name.is_empty() {
            let mut store = self.connections.lock().unwrap();
            match edit {
                GroupEdit::New => {
                    if !store.groups.groups.contains(&name) {
                        store.groups.groups.push(name);
                    }
                }
                GroupEdit::Rename(old) if old != name => {
                    // Renaming onto an existing group merges the two.
                    for c in store.connections.iter_mut().filter(|c| c.group.as_deref() == Some(old.as_str())) {
                        c.group = Some(name.clone());
                    }
                    let groups = &mut store.groups.groups;
                    match (groups.iter().position(|g| *g == old), groups.contains(&name)) {
                        (Some(i), false) => groups[i] = name.clone(),
                        (Some(i), true) => {
                            groups.remove(i);
                        }
                        _ => {}
                    }
                    store.groups.collapsed.retain(|g| *g != old);
                }
                GroupEdit::Rename(_) => {}
            }
            if store.save().is_err() {
                self.manager.error = Some("Failed to update groups".into());
            }
        }
        cx.notify();
    }

    fn ungroup_all(&mut self, group: &str, cx: &mut Context<Self>) {
        let mut store = self.connections.lock().unwrap();
        for c in store.connections.iter_mut().filter(|c| c.group.as_deref() == Some(group)) {
            c.group = None;
        }
        store.groups.groups.retain(|g| g != group);
        store.groups.collapsed.retain(|g| g != group);
        if store.save().is_err() {
            self.manager.error = Some("Failed to update groups".into());
        }
        drop(store);
        self.manager.confirm_ungroup = None;
        cx.notify();
    }

    fn toggle_manager_group(&mut self, group: &str, cx: &mut Context<Self>) {
        let mut store = self.connections.lock().unwrap();
        let collapsed = &mut store.groups.collapsed;
        match collapsed.iter().position(|g| g == group) {
            Some(i) => {
                collapsed.remove(i);
            }
            None => collapsed.push(group.to_owned()),
        }
        let _ = store.save();
        drop(store);
        cx.notify();
    }

    // ── Rendering ───────────────────────────────────────────────────────────

    pub(crate) fn render_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tab = self.settings_tab?;
        let tab_button = |key: SettingsTab, id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let active = tab == key;
            div()
                .id(id)
                .px(px(14.))
                .py(px(7.))
                .rounded(px(9.))
                .border_1()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .map(|d| {
                    if active {
                        d.border_color(hex(0x2f5a82)).bg(hexa(0x228df2, 0.14)).text_color(ACCENT)
                    } else {
                        d.border_color(hexa(0, 0.)).text_color(TEXT_MUTED).hover(|d| d.text_color(TEXT_PRIMARY))
                    }
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if key == SettingsTab::Plugins {
                        crate::plugin::rediscover(cx);
                    }
                    this.settings_tab = Some(key);
                    this.ensure_settings_controls(cx);
                    cx.notify();
                }))
        };

        let body = match tab {
            SettingsTab::General => self.render_general(window, cx),
            SettingsTab::Skills => self.render_skills(cx),
            SettingsTab::Ssh => self.render_manager(window, cx),
            SettingsTab::Plugins => self.render_plugins(cx),
            SettingsTab::Remote => self.render_remote(cx),
        };

        let dirty = self.settings_dirty_count();
        let close_light = div()
            .group("settings-lights")
            .flex()
            .flex_none()
            .items_center()
            .pr(px(4.))
            .child(
                div()
                    .id("settings-close")
                    .size(px(12.))
                    .flex_none()
                    .rounded_full()
                    .bg(LIGHT_RED)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::new("Close (Esc)").build(window, cx))
                    .child(
                        svg()
                            .path(crate::assets::icon("light-close"))
                            .size(px(12.))
                            .text_color(hexa(0x000000, 0.))
                            .group_hover("settings-lights", |s| s.text_color(hexa(0x000000, 0.55))),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.request_close_settings(cx))),
            );

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(border())
            .child(close_light)
            .child(
                div()
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(hexa(0x228df2, 0.16))
                    .child(svg().path(crate::assets::icon("gear")).size(px(14.)).text_color(ACCENT)),
            )
            .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("Settings"))
            .child(
                div()
                    .ml(px(8.))
                    .flex()
                    .gap(px(4.))
                    .child(tab_button(SettingsTab::General, "tab-general", "General", cx))
                    .child(tab_button(SettingsTab::Skills, "tab-skills", "Skills", cx))
                    .child(tab_button(SettingsTab::Ssh, "tab-ssh", "SSH Connections", cx))
                    .child(tab_button(SettingsTab::Plugins, "tab-plugins", "Plugins", cx))
                    .child(tab_button(SettingsTab::Remote, "tab-remote", "Remote", cx)),
            )
            .child(div().flex_1())
            .when(dirty > 0, |d| {
                d.child(div().text_size(px(12.)).text_color(TEXT_MUTED).child(if dirty == 1 { "1 unsaved change".to_owned() } else { format!("{dirty} unsaved changes") }))
                    .child(header_button("settings-discard", "Discard", false).on_click(cx.listener(|this, _, window, cx| this.discard_settings(window, cx))))
            })
            .child(
                header_button("settings-save", "Save", true)
                    .when(dirty == 0, |d| d.opacity(0.4).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| this.save_settings_draft(cx))),
            );

        let confirm_dialog = self.manager.confirm_close.then(|| {
            let msg = if dirty == 1 {
                "You have 1 unsaved change. Save before closing?".to_owned()
            } else {
                format!("You have {dirty} unsaved changes. Save before closing?")
            };
            div()
                .id("settings-confirm-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(hexa(0, 0.48))
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.manager.confirm_close = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("settings-confirm-dialog")
                        .w(px(380.))
                        .max_w(relative(0.9))
                        .p(px(20.))
                        .rounded(px(12.))
                        .bg(bg_surface())
                        .border_1()
                        .border_color(border())
                        .shadow(vec![BoxShadow {
                            color: c(hexa(0, 0.55)),
                            offset: point(px(0.), px(16.)),
                            blur_radius: px(48.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).text_color(TEXT_PRIMARY).child("Unsaved changes"))
                        .child(div().mt(px(8.)).text_size(px(12.5)).line_height(px(18.)).text_color(TEXT_MUTED).child(msg))
                        .child(
                            div()
                                .mt(px(18.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("settings-confirm-discard")
                                        .px(px(14.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(hexa(0xf14c4c, 0.14))
                                        .border_1()
                                        .border_color(hexa(0xf14c4c, 0.35))
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ACCENT_RED)
                                        .cursor_pointer()
                                        .hover(|d| d.bg(hexa(0xf14c4c, 0.22)))
                                        .child("Discard")
                                        .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx))),
                                )
                                .child(div().flex_1())
                                .child(header_button("settings-confirm-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                                    this.manager.confirm_close = false;
                                    cx.notify();
                                })))
                                .child(header_button("settings-confirm-save", "Save", true).on_click(cx.listener(|this, _, _, cx| {
                                    this.save_settings_draft(cx);
                                    this.close_settings(cx);
                                }))),
                        ),
                )
        });

        let modal = div()
            .id("settings")
            .relative()
            .w(px(1020.))
            .max_w(relative(1.))
            .h(relative(0.88))
            .max_h(px(780.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(bg_surface())
            .border_1()
            .border_color(border())
            .rounded(px(14.))
            .shadow(vec![BoxShadow {
                color: c(hexa(0, 0.58)),
                offset: point(px(0.), px(24.)),
                blur_radius: px(70.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().bg(if tab == SettingsTab::Ssh { bg_surface() } else { bg_primary() }).child(body))
            .children(confirm_dialog);

        // Centered modal over a dimmed backdrop; Escape or clicking outside closes (or prompts when dirty).
        Some(
            div()
                .id("settings-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .px(px(28.))
                .py(px(40.))
                .bg(hexa(0, 0.58))
                .occlude()
                .track_focus(&self.settings_focus)
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.manager.confirm_close {
                        this.manager.confirm_close = false;
                        cx.notify();
                    } else {
                        this.request_close_settings(cx);
                    }
                }))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" && this.handle_settings_escape(cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(modal)
                .into_any_element(),
        )
    }

    fn render_manager(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let store = self.connections.lock().unwrap();
        let connections = store.connections.clone();
        let groups = store.groups.clone();
        drop(store);

        let mut names = groups.groups.clone();
        for c in &connections {
            if let Some(g) = &c.group
                && !names.contains(g)
            {
                names.push(g.clone());
            }
        }

        let mut list: Vec<AnyElement> = Vec::new();
        if self.manager.group_edit == Some(GroupEdit::New)
            && let Some(input) = &self.manager.group_input
        {
            list.push(div().mb(px(6.)).child(group_field(input)).into_any_element());
        }
        if connections.is_empty() && names.is_empty() {
            list.push(
                div()
                    .py(px(30.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(13.)).text_color(TEXT_MUTED).child("No saved connections"))
                    .child(header_button("mgr-first", "Add your first connection", false).on_click(cx.listener(|this, _, window, cx| this.open_editor(None, None, window, cx))))
                    .into_any_element(),
            );
        } else if names.is_empty() {
            list.extend(connections.iter().map(|c| self.manager_row(c, cx)));
        } else {
            for g in &names {
                let members: Vec<&SavedConnection> = connections.iter().filter(|c| c.group.as_ref() == Some(g)).collect();
                let collapsed = groups.collapsed.contains(g);
                list.push(self.group_header(g, members.len(), collapsed, true, cx));
                if !collapsed {
                    let rows: Vec<AnyElement> = members.iter().map(|c| self.manager_row(c, cx)).collect();
                    list.push(
                        div()
                            .pl(px(14.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(rows.is_empty(), |d| {
                                d.child(div().pl(px(20.)).py(px(6.)).text_size(px(11.)).text_color(TEXT_MUTED).child("Empty — add connections with “+ Add”"))
                            })
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
            let ungrouped: Vec<&SavedConnection> = connections.iter().filter(|c| c.group.is_none()).collect();
            let collapsed = groups.collapsed.iter().any(|g| g == "\u{0}ungrouped");
            list.push(self.group_header("Ungrouped", ungrouped.len(), collapsed, false, cx));
            if !collapsed {
                list.push(div().pl(px(14.)).flex().flex_col().gap(px(2.)).children(ungrouped.iter().map(|c| self.manager_row(c, cx))).into_any_element());
            }
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(border())
                    .child(div().flex_1().text_size(px(15.)).font_weight(FontWeight::BOLD).child("SSH Connections"))
                    .child(header_button("mgr-group", "+ Group", false).on_click(cx.listener(|this, _, window, cx| this.start_group_edit(GroupEdit::New, window, cx))))
                    .child(header_button("mgr-add", "+ Add", true).on_click(cx.listener(|this, _, window, cx| this.open_editor(None, None, window, cx)))),
            )
            .when_some(self.manager.error.clone(), |d, e| {
                d.child(div().px(px(20.)).py(px(8.)).bg(hexa(0xf14c4c, 0.08)).text_size(px(12.)).text_color(ACCENT_RED).child(e))
            })
            .child(div().id("mgr-list").flex_1().min_h_0().overflow_y_scroll().px(px(12.)).py(px(8.)).flex().flex_col().gap(px(2.)).children(list))
            .into_any_element()
    }

    fn group_header(&self, name: &str, count: usize, collapsed: bool, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let key = if editable { name.to_owned() } else { "\u{0}ungrouped".to_owned() };
        if self.manager.group_edit == Some(GroupEdit::Rename(name.to_owned()))
            && let Some(input) = &self.manager.group_input
        {
            return div().py(px(2.)).child(group_field(input)).into_any_element();
        }
        let hover = SharedString::from(format!("grp-{key}"));
        let (k_toggle, k_add, k_ren, k_del, k_yes) = (key.clone(), name.to_owned(), name.to_owned(), name.to_owned(), name.to_owned());
        let confirming = self.manager.confirm_ungroup.as_deref() == Some(name);
        div()
            .id(SharedString::from(format!("grp-{key}")))
            .group(hover.clone())
            .px(px(8.))
            .py(px(6.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(TEXT_MUTED)
            .cursor_pointer()
            .hover(|d| d.bg(bg_hover()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_manager_group(&k_toggle, cx)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered && this.manager.confirm_ungroup.is_some() {
                    this.manager.confirm_ungroup = None;
                    cx.notify();
                }
            }))
            .child(div().w(px(12.)).child(if collapsed { "▸" } else { "▾" }))
            .child(div().text_color(TEXT_PRIMARY).child(name.to_uppercase()))
            .child(div().flex_1())
            .child(div().group_hover(hover.clone(), |s| s.invisible()).child(count.to_string()))
            .when(editable, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .invisible()
                        .group_hover(hover, |s| s.visible())
                        .child(small_button(SharedString::from(format!("grp-add-{key}")), "+ Add").on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_editor(None, Some(k_add.clone()), window, cx);
                        })))
                        .child(small_button(SharedString::from(format!("grp-ren-{key}")), "Rename").on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_group_edit(GroupEdit::Rename(k_ren.clone()), window, cx);
                        })))
                        .map(|d| {
                            if confirming {
                                d.child(
                                    small_button(SharedString::from(format!("grp-yes-{key}")), "Ungroup all")
                                        .bg(ACCENT_RED)
                                        .text_color(bg_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.ungroup_all(&k_yes, cx);
                                        })),
                                )
                            } else {
                                d.child(small_button(SharedString::from(format!("grp-del-{key}")), "Delete").text_color(ACCENT_RED).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.manager.confirm_ungroup = Some(k_del.clone());
                                        cx.notify();
                                    },
                                )))
                            }
                        }),
                )
            })
            .into_any_element()
    }

    fn manager_row(&self, c: &SavedConnection, cx: &mut Context<Self>) -> AnyElement {
        let id = c.id.clone();
        let hover = SharedString::from(format!("mrow-{id}"));
        let tested = self.manager.tested.get(&id).cloned();
        let testing = self.manager.testing.contains(&id);
        let confirming = self.manager.confirm_delete.as_deref() == Some(id.as_str());
        let dot = match &tested {
            Some(Ok(())) => ACCENT_GREEN,
            Some(Err(_)) => ACCENT_RED,
            None => border(),
        };
        let auth = if c.auth_method == AuthMethod::PrivateKey { "key" } else { "password" };
        let (t_id, e_id, d_id, x_id, y_id) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());

        div()
            .id(SharedString::from(format!("mrow-{id}")))
            .group(hover.clone())
            .px(px(12.))
            .py(px(10.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .hover(|d| d.bg(bg_hover()))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered && this.manager.confirm_delete.as_deref() == Some(x_id.as_str()) {
                    this.manager.confirm_delete = None;
                    cx.notify();
                }
            }))
            .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(c.label.clone()))
                    .child(
                        div()
                            .flex()
                            .text_size(px(11.))
                            .text_color(TEXT_MUTED)
                            .child(format!("{}@{}:{}", c.username, c.host, c.port))
                            .child(div().ml(px(8.)).opacity(0.6).child(auth)),
                    )
                    .when_some(tested.and_then(|t| t.err()), |d, e| d.child(div().text_size(px(10.)).text_color(ACCENT_RED).child(e))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .invisible()
                    .group_hover(hover, |s| s.visible())
                    .when(testing || confirming, |d| d.visible())
                    .child(
                        small_button(SharedString::from(format!("m-test-{id}")), if testing { "Testing…" } else { "Test" })
                            .on_click(cx.listener(move |this, _, _, cx| this.test_connection(t_id.clone(), cx))),
                    )
                    .child(small_button(SharedString::from(format!("m-edit-{id}")), "Edit").on_click(cx.listener(move |this, _, window, cx| this.open_editor(Some(e_id.clone()), None, window, cx))))
                    .child(
                        small_button(SharedString::from(format!("m-dup-{id}")), "Duplicate")
                            .tooltip(|window, cx| Tooltip::new("Copy this connection (password and key included)").build(window, cx))
                            .on_click(cx.listener(move |this, _, window, cx| this.duplicate_connection(&d_id, window, cx))),
                    )
                    .map(|d| {
                        if confirming {
                            d.child(
                                small_button(SharedString::from(format!("m-yes-{id}")), "Confirm")
                                    .bg(ACCENT_RED)
                                    .text_color(bg_primary())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.manager.confirm_delete = None;
                                        this.delete_connection(&y_id, cx);
                                    })),
                            )
                        } else {
                            d.child(small_button(SharedString::from(format!("m-del-{id}")), "Delete").text_color(ACCENT_RED).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.manager.confirm_delete = Some(id.clone());
                                    cx.notify();
                                },
                            )))
                        }
                    }),
            )
            .into_any_element()
    }
}

fn group_field(input: &Entity<InputState>) -> Div {
    div()
        .px(px(10.))
        .py(px(2.))
        .rounded(px(6.))
        .bg(bg_primary())
        .border_1()
        .border_color(ACCENT)
        .text_size(px(12.))
        .child(Input::new(input).appearance(false).xsmall())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{EscapeAction, decide_settings_escape, overlay, stage};
    use crate::app_settings::Settings;

    fn map(v: Value) -> Settings {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn the_draft_shows_over_the_saved_settings_and_null_removes() {
        let saved = map(json!({ "muteAll": false, "focusModeHotkey": "cmd-shift-f", "other": 1 }));
        let draft = map(json!({ "muteAll": true, "focusModeHotkey": null }));
        assert_eq!(overlay(saved, &draft), map(json!({ "muteAll": true, "other": 1 })));
    }

    #[test]
    fn staging_a_key_back_to_its_saved_value_drops_it() {
        let saved = map(json!({ "muteAll": false }));
        let mut draft = Settings::new();
        stage(&mut draft, &saved, &[("muteAll", true.into()), ("focusModeHotkey", Value::Null)]);
        // Null for a key that isn't saved changes nothing.
        assert_eq!(draft, map(json!({ "muteAll": true })));
        stage(&mut draft, &saved, &[("muteAll", false.into())]);
        assert!(draft.is_empty());
    }

    #[test]
    fn edits_made_from_the_shown_settings_add_up() {
        // Two skill switches: the second is built from what the first staged.
        let saved = map(json!({ "skillsOff": [] }));
        let mut draft = Settings::new();
        stage(&mut draft, &saved, &[("skillsOff", json!(["a"]))]);
        let shown = overlay(saved.clone(), &draft);
        let mut off = shown["skillsOff"].as_array().unwrap().clone();
        off.push("b".into());
        stage(&mut draft, &saved, &[("skillsOff", Value::Array(off))]);
        assert_eq!(overlay(saved, &draft)["skillsOff"], json!(["a", "b"]));
    }

    #[test]
    fn escape_respects_inner_overlays_and_unsaved_changes() {
        assert_eq!(decide_settings_escape(true, false, false, false, false, false, 0), EscapeAction::PassThrough);
        assert_eq!(decide_settings_escape(false, true, false, false, false, false, 0), EscapeAction::PassThrough);
        assert_eq!(decide_settings_escape(false, false, true, false, false, false, 2), EscapeAction::DismissConfirmClose);
        assert_eq!(decide_settings_escape(false, false, false, true, false, false, 1), EscapeAction::CloseSoundMenu);
        assert_eq!(decide_settings_escape(false, false, false, false, true, false, 1), EscapeAction::CloseWslMenu);
        assert_eq!(decide_settings_escape(false, false, false, false, false, true, 1), EscapeAction::CancelGroupEdit);
        assert_eq!(decide_settings_escape(false, false, false, false, false, false, 1), EscapeAction::PromptDiscard);
        assert_eq!(decide_settings_escape(false, false, false, false, false, false, 0), EscapeAction::Close);
    }
}
