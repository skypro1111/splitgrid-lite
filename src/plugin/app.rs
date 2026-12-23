//! The app's side of plugin panes: making a pane for each plugin container whose plugin is installed and on,
//! dropping panes whose container or plugin went away, saving what a plugin persists, enabling a plugin from a
//! pane, and the header title and placeholders the grid draws.
//!
//! A pane entity exists only while its plugin is installed, valid and switched on. A container whose plugin is
//! off or missing keeps its content untouched (`pluginId`, `pluginState` and whatever else round-trip) and shows a
//! placeholder; switching the plugin on (or installing it and pressing Reload) starts it on the next frame.

use std::collections::HashSet;

use gpui_kit::*;
// Zoom-aware: scales with the whole-window UI zoom (crate::ui).
use crate::ui::px;

use super::Availability;
use super::pane::{PluginPane, PluginPaneEvent};
use crate::app::AppView;
use crate::model::workspace::{ContainerContent, ContentType};
use crate::theme::*;

/// A live plugin pane and the app's subscription to it.
pub(crate) struct Entry {
    pub pane: Entity<PluginPane>,
    _subscription: Subscription,
}

/// App-side bookkeeping, one per window.
#[derive(Default)]
pub(crate) struct PluginPanes {
    pub(crate) panes: std::collections::HashMap<String, Entry>,
    /// The registry generation the panes were last checked against.
    seen_generation: u64,
    /// Empty containers whose type picker has been shown (a new one triggers a rediscovery).
    pickers_seen: HashSet<String>,
}

impl AppView {
    /// This window's pane for a plugin container, if its plugin is running here.
    pub(crate) fn plugin_pane(&self, container_id: &str) -> Option<Entity<PluginPane>> {
        self.plugins.panes.get(container_id).map(|e| e.pane.clone())
    }

    /// Once per frame: drop panes whose container is gone (closed pane or workspace, another environment) or
    /// whose plugin was switched off, uninstalled or changed; make panes for the active workspace's plugin
    /// containers whose plugin is on; and read the plugins folder again when a type picker appears.
    pub(crate) fn ensure_plugin_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rediscover_for_new_pickers(cx);

        let generation = super::generation(cx);
        let alive: HashSet<&str> =
            self.state.workspaces.iter().flat_map(|w| w.containers.iter()).filter(|c| c.content.kind == ContentType::Plugin).map(|c| c.id.as_str()).collect();
        let registry_changed = generation != self.plugins.seen_generation;
        self.plugins.seen_generation = generation;
        let gone: Vec<String> = self
            .plugins
            .panes
            .iter()
            .filter(|(id, e)| {
                !alive.contains(id.as_str())
                    || (registry_changed
                        && !matches!(super::registry(cx).map(|r| r.availability(e.pane.read(cx).plugin_id())), Some(Availability::Enabled(m)) if m == e.pane.read(cx).manifest()))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.drop_plugin_pane(&id, window, cx);
        }

        let Some(ws) = self.state.active() else { return };
        let wanted: Vec<String> = ws
            .live_ids()
            .into_iter()
            .filter(|id| !self.plugins.panes.contains_key(id))
            .filter(|id| ws.container(id).is_some_and(|c| c.content.kind == ContentType::Plugin))
            .collect();
        for id in wanted {
            self.open_plugin_pane(&id, window, cx);
        }
    }

    /// A type picker that wasn't on screen last frame is about to show: the plugins folder may have changed.
    fn rediscover_for_new_pickers(&mut self, cx: &mut Context<Self>) {
        let empty: HashSet<String> = self
            .state
            .active()
            .map(|w| w.leaves().into_iter().filter(|id| w.container(id).is_some_and(|c| c.content.kind == ContentType::Empty)).collect())
            .unwrap_or_default();
        let new = empty.iter().any(|id| !self.plugins.pickers_seen.contains(id));
        self.plugins.pickers_seen = empty;
        if new {
            super::rediscover(cx);
        }
    }

    /// The pane for a plugin container (any workspace of this window), made now if it has none and its plugin is
    /// installed and on. For the agent bridge, so a pane can be driven before the next frame, or in a workspace
    /// that isn't shown. None for another container type, or a plugin that is off or missing.
    pub(crate) fn open_plugin_pane(&mut self, container_id: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<PluginPane>> {
        if let Some(e) = self.plugins.panes.get(container_id) {
            return Some(e.pane.clone());
        }
        let content = self.state.workspaces.iter().find_map(|w| w.container(container_id)).map(|c| c.content.clone())?;
        let plugin_id = content.plugin_id()?;
        let manifest = match super::registry(cx)?.availability(&plugin_id) {
            Availability::Enabled(m) => m.clone(),
            _ => return None,
        };
        let data_dir = super::data_dir(cx)?;
        let state = content.plugin_state().cloned();
        let hint = self.plugin_size_hint(container_id, !manifest.toolbar.is_empty());
        let id = container_id.to_owned();
        let pane = cx.new(|cx| PluginPane::new(id.clone(), manifest, state, hint, data_dir, window, cx));
        let pid = id.clone();
        let subscription = cx.subscribe_in(&pane, window, move |this, _pane, ev: &PluginPaneEvent, _window, cx| match ev {
            PluginPaneEvent::State(value) => {
                if let Some(c) = this.state.workspaces.iter_mut().find_map(|w| w.container_mut(&pid))
                    && c.content.set_plugin_state(value.clone())
                {
                    this.changed(cx);
                }
            }
            PluginPaneEvent::Title => cx.notify(),
            PluginPaneEvent::Focused => {
                // The pane already took the keyboard; the workspace follows.
                this.set_focused_pane(&pid, cx);
                cx.notify();
            }
        });
        self.plugins.panes.insert(id, Entry { pane: pane.clone(), _subscription: subscription });
        Some(pane)
    }

    /// The pane's body size from the last frame's tile, for `init` before the pane is laid out.
    fn plugin_size_hint(&self, id: &str, toolbar: bool) -> Option<(f32, f32)> {
        let tile = *self.pane_bounds.borrow().get(id)?;
        let (pad, header) = (f32::from(px(crate::grid::PANE_PADDING)), f32::from(px(crate::grid::HEADER_H)));
        let strip = if toolbar { f32::from(px(28.)) } else { 0. };
        let w = f32::from(tile.size.width) - 2. * pad;
        let h = f32::from(tile.size.height) - pad - f32::from(px(crate::grid::PANE_PADDING_TOP)) - header - strip;
        (w > 0. && h > 0.).then_some((w, h))
    }

    /// Stop a plugin pane and free its last frame.
    pub(crate) fn drop_plugin_pane(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.plugins.panes.remove(id) {
            entry.pane.update(cx, |p, cx| p.shutdown(window, cx));
        }
    }

    /// Make container `id` (any workspace of this window) a pane of plugin `plugin_id`. False when there is no
    /// such container, or the plugin isn't installed and on. The pane starts on the next frame, or at once
    /// through [`AppView::open_plugin_pane`].
    pub(crate) fn fill_plugin(&mut self, id: &str, plugin_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(name) = super::registry(cx).and_then(|r| match r.availability(plugin_id) {
            Availability::Enabled(m) => Some(m.name.clone()),
            _ => None,
        }) else {
            return false;
        };
        let Some(ws) = self.state.workspaces.iter_mut().find(|w| w.container(id).is_some()) else { return false };
        if let Some(c) = ws.container_mut(id) {
            c.content = ContainerContent::plugin(plugin_id, &name);
        }
        ws.focused_container_id = Some(id.to_owned());
        self.ssh_errors.remove(id);
        self.focus_pending_now();
        self.changed(cx);
        true
    }

    /// The header's title for a plugin container: the plugin's title, else its name, else "Plugin".
    pub(crate) fn plugin_title(&self, id: &str, content: &ContainerContent, cx: &App) -> String {
        if let Some(pane) = self.plugins.panes.get(id) {
            let pane = pane.pane.read(cx);
            return pane.title().map(str::to_owned).unwrap_or_else(|| pane.manifest().name.clone());
        }
        self.plugin_name(content, cx).unwrap_or_else(|| ContentType::Plugin.label().to_owned())
    }

    /// The plugin's own name for a plugin container (the sidebar, collapsed chips): the installed manifest's, else
    /// the name the container was made with, else the plugin id. None for any other container.
    pub(crate) fn plugin_name(&self, content: &ContainerContent, cx: &App) -> Option<String> {
        let id = content.plugin_id();
        if content.kind != ContentType::Plugin {
            return None;
        }
        let installed = id.as_deref().and_then(|pid| super::registry(cx).and_then(|r| r.get(pid)).map(|m| m.name.clone()));
        installed.or_else(|| content.label.clone().filter(|l| !l.is_empty())).or(id)
    }

    /// The body of a plugin container that has no pane: its plugin is off or missing (or not started yet).
    pub(crate) fn render_plugin_placeholder(&self, id: &str, content: &ContainerContent, cx: &mut Context<Self>) -> AnyElement {
        let plugin_id = content.plugin_id().unwrap_or_default();
        let availability = super::registry(cx).map(|r| r.availability(&plugin_id));
        let base = div().size_full().flex().flex_col().items_center().justify_center().gap(px(10.)).p(px(16.)).text_size(px(12.)).text_color(TEXT_MUTED);
        let settings_link = |cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("plugin-settings-{id}")))
                .text_color(ACCENT)
                .cursor_pointer()
                .hover(|d| d.underline())
                .child("Settings → Plugins")
                .on_click(cx.listener(|this, _, _, cx| this.open_settings(crate::settings::SettingsTab::Plugins, cx)))
        };
        match availability {
            Some(Availability::Disabled(m)) => {
                let pid = plugin_id.clone();
                base.child(div().text_center().child(format!("Plugin {} is disabled", m.name)))
                    .child(
                        div()
                            .id(SharedString::from(format!("plugin-enable-{id}")))
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(5.))
                            .bg(ACCENT)
                            .text_color(bg_primary())
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|d| d.opacity(0.85))
                            .child("Enable")
                            .on_click(cx.listener(move |_, _, _, cx| super::set_enabled(&pid, true, cx))),
                    )
                    .child(div().flex().gap(px(4.)).child("Plugins are switched on and off in").child(settings_link(cx)))
                    .into_any_element()
            }
            Some(Availability::NotInstalled) | None => {
                let shown = if plugin_id.is_empty() { "?".to_owned() } else { plugin_id };
                let dir = super::registry(cx).map(|r| r.dir().display().to_string()).unwrap_or_default();
                base.child(div().text_center().child(format!("Plugin {shown} is not installed")))
                    .child(div().text_center().text_size(px(11.)).child(format!("Put its folder in {dir}, then press Reload in")))
                    .child(settings_link(cx))
                    .into_any_element()
            }
            // On, but no pane yet (made on the next frame).
            Some(Availability::Enabled(_)) => base.into_any_element(),
        }
    }
}
