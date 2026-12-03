//! Settings → Plugins: the plugins in `<data>/plugins`, each with its switch, the folders that aren't valid
//! plugins and why, the folder itself (Open folder creates it if needed) and Reload.
//!
//! The switches follow Settings' draft: they stage, Save applies (and starts or stops the plugin's panes in
//! every window), Discard or closing drops them. They are Lite-only settings (native-settings.json), so they
//! have a draft of their own (`ManagerState::plugins_draft`) rather than the app-settings one.

use std::collections::BTreeMap;

use gpui_kit::*;

use super::{card, ghost_button, toggle_owned};
use crate::app::AppView;
use crate::theme::*;
use crate::ui::px;

const MONO: &str = "JetBrains Mono";

impl AppView {
    pub(super) fn render_plugins(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(registry) = crate::plugin::registry(cx) else {
            return div().into_any_element();
        };
        let dir = registry.dir().to_path_buf();
        let shown_dir = dir.display().to_string();
        let plugins = registry.plugins().to_vec();
        let invalid = registry.invalid().to_vec();
        let enabled: Vec<bool> = plugins.iter().map(|m| self.manager.plugins_draft.get(&m.id).copied().unwrap_or_else(|| registry.is_enabled(&m.id))).collect();

        let head = card(
            "Plugins",
            Some("A plugin adds a pane type: a program that draws the pane and answers commands. Each one is a folder with a plugin.json in the plugins folder below. Plugins are off until you switch them on here; each open pane of a plugin that is on runs its own process."),
        )
        .child(
            div()
                .mt(px(14.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().truncate().font_family(MONO).text_size(px(11.)).text_color(TEXT_MUTED).child(shown_dir))
                .child(ghost_button("plugins-open-dir", "Open folder").on_click(move |_, _, cx| {
                    // Made on demand, never at startup.
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        log::error!("creating {}: {e}", dir.display());
                        return;
                    }
                    cx.open_with_system(&dir);
                }))
                .child(ghost_button("plugins-reload", "Reload").on_click(|_, _, cx| crate::plugin::rediscover(cx))),
        );

        let mut list = card("Installed", None);
        if plugins.is_empty() {
            list = list.child(div().mt(px(10.)).text_size(px(12.)).text_color(TEXT_MUTED).child("No plugins installed."));
        }
        for (i, (m, on)) in plugins.iter().zip(enabled).enumerate() {
            let color = crate::plugin::input::parse_hex_color(&m.color).unwrap_or(ACCENT);
            let id = m.id.clone();
            let desc = if m.description.is_empty() { m.id.clone() } else { format!("{} · {}", m.id, m.description) };
            let switch = toggle_owned(
                format!("plugin-{}", m.id).into(),
                format!("{} {}", m.name, m.version).into(),
                Some(desc.into()),
                on,
                false,
                move |this, on, cx| this.stage_plugin(&id, on, cx),
                cx,
            );
            list = list.child(
                div()
                    .mt(px(if i == 0 { 14. } else { 18. }))
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(border())
                            .text_size(px(13.))
                            .text_color(color)
                            .child(m.glyph.clone()),
                    )
                    .child(div().flex_1().min_w_0().child(switch)),
            );
        }

        let problems = (!invalid.is_empty()).then(|| {
            let mut c = card("Not loaded", Some("These folders in the plugins folder aren't valid plugins."));
            for (i, bad) in invalid.iter().enumerate() {
                let folder = bad.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                c = c.child(
                    div()
                        .mt(px(if i == 0 { 14. } else { 10. }))
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT_PRIMARY).child(folder))
                        .child(div().mt(px(2.)).text_size(px(11.)).line_height(px(17.)).text_color(ACCENT_YELLOW).child(bad.error.to_string())),
                );
            }
            c
        });

        div().id("settings-plugins").size_full().overflow_y_scroll().bg(bg_primary()).p(px(20.)).child(head).child(list).children(problems).into_any_element()
    }

    fn stage_plugin(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let saved = crate::plugin::registry(cx).is_some_and(|r| r.is_enabled(id));
        stage_switch(&mut self.manager.plugins_draft, id, on, saved);
        cx.notify();
    }
}

/// Stage a plugin's switch; a value equal to the saved one is dropped from the draft (as `stage` does for app
/// settings).
fn stage_switch(draft: &mut BTreeMap<String, bool>, id: &str, on: bool, saved: bool) {
    if on == saved {
        draft.remove(id);
    } else {
        draft.insert(id.to_owned(), on);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::stage_switch;

    #[test]
    fn a_switch_back_to_its_saved_value_leaves_the_draft() {
        let mut draft = BTreeMap::new();
        stage_switch(&mut draft, "forma", true, false);
        assert_eq!(draft.get("forma"), Some(&true));
        stage_switch(&mut draft, "forma", false, false);
        assert!(draft.is_empty());
        stage_switch(&mut draft, "other", false, true);
        assert_eq!(draft.get("other"), Some(&false));
    }
}
