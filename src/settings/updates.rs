//! Settings → General → Updates card.
//!
//! Displays the running SplitGrid Lite version, automatic update check switch
//! (stored in `native-settings.json`), and live status/controls for checking,
//! downloading, verifying, and applying signed updates.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::ui::px;

use super::{card, control, ghost_button, hint, row, toggle};
use crate::app::AppView;
use crate::model::store::UpdateChannel;
use crate::theme::*;
use crate::updater::install::InstallEligibility;
use crate::updater::verify::{build_channel, current_platform, current_version, format_bytes};
use crate::updater::{self, UpdateStatus};

fn accent_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.))
        .py(px(8.))
        .rounded(px(9.))
        .bg(ACCENT)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hex(0xffffff))
        .cursor_pointer()
        .hover(|d| d.opacity(0.9))
        .child(label)
}

impl AppView {
    pub(crate) fn render_updates(&self, cx: &mut Context<Self>) -> AnyElement {
        let status = updater::status(cx);
        let auto_check = updater::auto_check_enabled(cx);
        let selected_channel = updater::channel(cx);
        let running_channel = build_channel();
        let busy = matches!(
            status,
            UpdateStatus::Downloading { .. } | UpdateStatus::Verifying { .. } | UpdateStatus::Installing { .. }
        );
        let version_line = format!("SplitGrid Lite v{} · {} ({})", current_version(), running_channel.label(), current_platform());

        let channel_btn = |ch: UpdateChannel, id: &'static str| {
            let active = selected_channel == ch;
            control(id, active)
                .text_color(if active {
                    if ch.is_nightly() { ACCENT_AMBER } else { ACCENT }
                } else {
                    TEXT_PRIMARY
                })
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .when(busy, |d| d.opacity(0.5).cursor_default())
                .child(ch.label())
                .when(!busy, |d| d.on_click(move |_, _, cx| updater::set_channel(ch, cx)))
        };

        let channel_picker = div()
            .mt(px(14.))
            .child(
                row("Release channel").child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(channel_btn(UpdateChannel::Stable, "update-channel-stable"))
                        .child(channel_btn(UpdateChannel::Nightly, "update-channel-nightly")),
                ),
            )
            .child(hint("Stable receives vetted releases. Nightly enables experimental features from main and switches in place on restart."));

        let body = match status {
            UpdateStatus::Idle => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(div().text_size(px(12.)).text_color(TEXT_MUTED).child(version_line))
                .child(ghost_button("update-check", "Check for updates").on_click(|_, _, cx| updater::check_now(true, cx))),

            UpdateStatus::Checking => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(div().text_size(px(12.)).text_color(TEXT_MUTED).child(format!("Checking {} releases…", selected_channel.label())))
                .child(ghost_button("update-checking", "Checking…").opacity(0.5)),

            UpdateStatus::UpToDate { checked_at } => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(12.)).text_color(TEXT_PRIMARY).child(version_line))
                        .child(div().text_size(px(11.)).text_color(ACCENT_GREEN).child(format!("Up to date · checked at {checked_at}"))),
                )
                .child(ghost_button("update-check-again", "Check again").on_click(|_, _, cx| updater::check_now(true, cx))),

            UpdateStatus::NotPublished { channel, checked_at } => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(12.)).text_color(TEXT_PRIMARY).child(version_line))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(TEXT_MUTED)
                                .child(format!("No {} release published yet · checked at {checked_at}", channel.label())),
                        ),
                )
                .child(ghost_button("update-check-again", "Check again").on_click(|_, _, cx| updater::check_now(true, cx))),

            UpdateStatus::Available(avail) => {
                let release_url = avail.release_url.clone();
                let release_url_notes = avail.release_url.clone();
                let dismiss_ver = avail.version.clone();
                let can_self_update = matches!(avail.eligibility, InstallEligibility::Allowed(_));
                let disabled_reason = match avail.eligibility {
                    InstallEligibility::Disabled(reason) => Some(reason),
                    InstallEligibility::Allowed(_) => None,
                };
                let size_text = avail.asset.size.map(|s| format!(" · {}", format_bytes(s))).unwrap_or_default();
                let header = if avail.is_channel_switch {
                    format!("Switch to {} v{}{size_text}", avail.channel.label(), avail.version)
                } else {
                    format!("SplitGrid Lite v{} is available{size_text}", avail.version)
                };
                let install_label = if avail.is_channel_switch {
                    match avail.channel {
                        UpdateChannel::Nightly => "Switch to Nightly & Restart",
                        UpdateChannel::Stable => "Switch to Stable & Restart",
                    }
                } else {
                    "Update & Restart"
                };

                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(ACCENT).child(header))
                                    .child(div().text_size(px(11.)).text_color(TEXT_MUTED).child(format!("Current: {version_line}"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .when(can_self_update, |d| {
                                        d.child(accent_button("update-install", install_label).on_click(|_, _, cx| updater::start_update(cx)))
                                    })
                                    .when(!can_self_update, |d| {
                                        d.child(accent_button("update-download", "Download Release").on_click(move |_, _, cx| cx.open_url(&release_url)))
                                    })
                                    .child(ghost_button("update-notes", "Release notes").on_click(move |_, _, cx| cx.open_url(&release_url_notes)))
                                    .child(ghost_button("update-dismiss", "Dismiss").on_click(move |_, _, cx| updater::dismiss_version(&dismiss_ver, cx))),
                            ),
                    )
                    .when(!avail.notes.is_empty(), |d| {
                        d.child(
                            div()
                                .p(px(10.))
                                .rounded(px(8.))
                                .bg(bg_primary())
                                .border_1()
                                .border_color(border())
                                .text_size(px(11.5))
                                .line_height(px(17.))
                                .text_color(TEXT_MUTED)
                                .child(avail.notes),
                        )
                    })
                    .when_some(disabled_reason, |d, reason| {
                        d.child(div().text_size(px(11.)).text_color(ACCENT_AMBER).child(reason))
                    })
            }

            UpdateStatus::Downloading { version, downloaded, total } => {
                let frac = total.filter(|t| *t > 0).map(|t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
                let detail = match (total, frac) {
                    (Some(tot), Some(f)) => format!("Downloading v{version}… {} / {} ({:.0}%)", format_bytes(downloaded), format_bytes(tot), f * 100.0),
                    _ => format!("Downloading v{version}… {}", format_bytes(downloaded)),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(TEXT_PRIMARY).child(detail))
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(bg_primary())
                            .overflow_hidden()
                            .child(div().h_full().w(relative(frac.unwrap_or(0.25))).rounded_full().bg(ACCENT)),
                    )
            }

            UpdateStatus::Verifying { version } => div()
                .text_size(px(12.))
                .text_color(TEXT_PRIMARY)
                .child(format!("Verifying signature and extracting v{version}…")),

            UpdateStatus::Installing { version } => div()
                .text_size(px(12.))
                .text_color(ACCENT_GREEN)
                .child(format!("Installing v{version} and restarting SplitGrid Lite…")),

            UpdateStatus::Error { message, release_url } => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(12.)).text_color(ACCENT_RED).child(message))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ghost_button("update-retry", "Retry").on_click(|_, _, cx| updater::check_now(true, cx)))
                        .when_some(release_url, |d, url| {
                            d.child(ghost_button("update-open-releases", "Open Releases").on_click(move |_, _, cx| cx.open_url(&url)))
                        }),
                ),
        };

        card(
            "Updates",
            Some("Check for signed SplitGrid Lite releases and update in place. Persistent terminal sessions stay alive across the restart."),
        )
        .child(div().mt(px(14.)).child(body))
        .child(channel_picker)
        .child(
            div().mt(px(14.)).child(toggle(
                "auto-check-updates",
                "Check for updates automatically",
                Some("Checks GitHub Releases quietly in the background after startup and every 12 hours."),
                auto_check,
                false,
                |_, v, cx| updater::set_auto_check(v, cx),
                cx,
            )),
        )
        .into_any_element()
    }
}
