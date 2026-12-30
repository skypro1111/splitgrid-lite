//! In-app self-updater for SplitGrid Lite (macOS + Windows).
//!
//! Checks GitHub Releases (`latest.json`), verifies Ed25519 signature + SHA-256,
//! downloads in the background with progress, stages a detached OS swapper, and
//! triggers a clean `cx.quit()` (preserving `splitgrid-ptyd` terminal sessions).

pub mod install;
pub mod verify;

use std::fs;
use std::time::Duration;

use chrono::Local;
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::*;

use crate::model::store::{Store, UpdateChannel};

/// Delay after startup before the first automatic update check.
const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(8);
/// Interval between automatic background update checks.
const PERIODIC_CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub channel: UpdateChannel,
    pub is_channel_switch: bool,
    pub notes: String,
    pub release_url: String,
    pub platform: String,
    pub asset: verify::PlatformAsset,
    pub eligibility: install::InstallEligibility,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate { checked_at: String },
    NotPublished { channel: UpdateChannel, checked_at: String },
    Available(AvailableUpdate),
    Downloading { version: String, downloaded: u64, total: Option<u64> },
    Verifying { version: String },
    Installing { version: String },
    Error { message: String, release_url: Option<String> },
}

enum Event {
    Status(Box<UpdateStatus>),
    ReadyToRestart,
}

struct UpdaterGlobal {
    status: UpdateStatus,
    tx: UnboundedSender<Event>,
    auto_check: bool,
    skipped_version: Option<String>,
    channel: UpdateChannel,
}

impl Global for UpdaterGlobal {}

fn global_mut(cx: &mut App) -> Option<&mut UpdaterGlobal> {
    cx.try_global::<UpdaterGlobal>().is_some().then(|| cx.global_mut::<UpdaterGlobal>())
}

/// Initialize the updater global, event loop, and periodic background checker.
pub fn init(store: &Store, cx: &mut App) {
    let settings = store.settings();
    let (tx, mut rx) = unbounded::<Event>();
    cx.set_global(UpdaterGlobal {
        status: UpdateStatus::Idle,
        tx,
        auto_check: settings.auto_check_updates,
        skipped_version: settings.skipped_update_version,
        channel: settings.update_channel.unwrap_or_else(verify::build_channel),
    });

    cx.spawn(async move |cx| {
        while let Some(ev) = rx.next().await {
            cx.update(|cx| match ev {
                Event::Status(status) => {
                    if let Some(g) = global_mut(cx) {
                        g.status = *status;
                    }
                    crate::windows::notify_all(cx);
                }
                Event::ReadyToRestart => {
                    log::info!("updater: helper spawned, quitting cleanly for restart");
                    cx.quit();
                }
            });
        }
    })
    .detach();

    // Background automatic checks (skipped when disabled via env var or Settings).
    if std::env::var_os("SPLITGRID_DISABLE_AUTO_UPDATE").is_some() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(INITIAL_CHECK_DELAY).await;
        loop {
            let should_check = cx.update(|cx| {
                cx.try_global::<UpdaterGlobal>().is_some_and(|g| {
                    g.auto_check
                        && matches!(
                            g.status,
                            UpdateStatus::Idle | UpdateStatus::UpToDate { .. } | UpdateStatus::NotPublished { .. } | UpdateStatus::Error { .. }
                        )
                })
            });
            if should_check {
                cx.update(|cx| check_now(false, cx));
            }
            cx.background_executor().timer(PERIODIC_CHECK_INTERVAL).await;
        }
    })
    .detach();
}

pub fn status(cx: &App) -> UpdateStatus {
    cx.try_global::<UpdaterGlobal>().map(|g| g.status.clone()).unwrap_or_default()
}

pub fn auto_check_enabled(cx: &App) -> bool {
    cx.try_global::<UpdaterGlobal>().is_none_or(|g| g.auto_check)
}

pub fn channel(cx: &App) -> UpdateChannel {
    cx.try_global::<UpdaterGlobal>().map(|g| g.channel).unwrap_or_else(verify::build_channel)
}

pub fn set_channel(next: UpdateChannel, cx: &mut App) {
    let changed = {
        let Some(g) = global_mut(cx) else { return };
        if g.channel == next
            || matches!(
                g.status,
                UpdateStatus::Downloading { .. } | UpdateStatus::Verifying { .. } | UpdateStatus::Installing { .. }
            )
        {
            return;
        }
        g.channel = next;
        g.skipped_version = None;
        g.status = UpdateStatus::Idle;
        true
    };
    if !changed {
        return;
    }
    let store = cx.global::<crate::windows::Shared>().store.clone();
    crate::model::store::enqueue_io(move || {
        if let Err(e) = store.update_auto_updates(|_, skipped, ch| {
            *skipped = None;
            *ch = Some(next);
        }) {
            log::error!("saving updateChannel: {e:#}");
        }
    });
    crate::windows::notify_all(cx);
    check_now(true, cx);
}

pub fn set_auto_check(enabled: bool, cx: &mut App) {
    if let Some(g) = global_mut(cx) {
        g.auto_check = enabled;
    }
    let store = cx.global::<crate::windows::Shared>().store.clone();
    crate::model::store::enqueue_io(move || {
        if let Err(e) = store.update_auto_updates(|auto, _, _| *auto = enabled) {
            log::error!("saving autoCheckUpdates: {e:#}");
        }
    });
    crate::windows::notify_all(cx);
}

pub fn dismiss_version(version: &str, cx: &mut App) {
    let ver = version.to_owned();
    if let Some(g) = global_mut(cx) {
        g.skipped_version = Some(ver.clone());
    }
    let store = cx.global::<crate::windows::Shared>().store.clone();
    crate::model::store::enqueue_io(move || {
        if let Err(e) = store.update_auto_updates(|_, skipped, _| *skipped = Some(ver)) {
            log::error!("saving skippedUpdateVersion: {e:#}");
        }
    });
    crate::windows::notify_all(cx);
}

/// True when the status bar should display a compact update indicator.
pub fn should_show_status_pill(cx: &App) -> bool {
    let Some(g) = cx.try_global::<UpdaterGlobal>() else { return false };
    match &g.status {
        UpdateStatus::Available(avail) => g.skipped_version.as_deref() != Some(avail.version.as_str()),
        UpdateStatus::Downloading { .. } | UpdateStatus::Verifying { .. } | UpdateStatus::Installing { .. } => true,
        _ => false,
    }
}

/// Trigger an asynchronous update check.
///
/// When `manual == false`, network errors and missing `latest.json` (404) are
/// logged quietly without surfacing an error banner.
pub fn check_now(manual: bool, cx: &mut App) {
    let Some(g) = global_mut(cx) else { return };
    if matches!(
        g.status,
        UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Verifying { .. } | UpdateStatus::Installing { .. }
    ) {
        return;
    }
    let tx = g.tx.clone();
    let target_channel = g.channel;
    let running_channel = verify::build_channel();
    if manual {
        g.status = UpdateStatus::Checking;
        crate::windows::notify_all(cx);
    }

    let manifest_url = std::env::var("SPLITGRID_UPDATE_MANIFEST_URL")
        .ok()
        .filter(|u| u.starts_with("https://"))
        .unwrap_or_else(|| verify::manifest_url_for(target_channel).to_owned());

    std::thread::Builder::new()
        .name("updater-check".into())
        .spawn(move || {
            let outcome = fetch_and_verify(&manifest_url, running_channel, target_channel);
            let checked_at = Local::now().format("%H:%M").to_string();
            match outcome {
                Ok(Some(verified)) => {
                    let eligibility = install::current_eligibility();
                    let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::Available(AvailableUpdate {
                        version: verified.version,
                        channel: target_channel,
                        is_channel_switch: target_channel != running_channel,
                        notes: verified.notes,
                        release_url: verified.release_url,
                        platform: verified.platform,
                        asset: verified.asset,
                        eligibility,
                    }))));
                }
                Ok(None) => {
                    if manual {
                        let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::UpToDate { checked_at })));
                    } else {
                        let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::Idle)));
                    }
                }
                Err(FetchError::NotFound) => {
                    if manual {
                        if target_channel != running_channel || target_channel.is_nightly() {
                            let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::NotPublished { channel: target_channel, checked_at })));
                        } else {
                            let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::UpToDate { checked_at })));
                        }
                    }
                }
                Err(FetchError::Other(msg)) => {
                    log::warn!("updater check failed: {msg}");
                    if manual {
                        let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::Error {
                            message: msg,
                            release_url: Some(verify::RELEASES_PAGE_URL.to_owned()),
                        })));
                    }
                }
            }
        })
        .ok();
}

/// Download, verify, stage, and apply the currently available update, then quit cleanly to restart.
pub fn start_update(cx: &mut App) {
    let Some(g) = global_mut(cx) else { return };
    let UpdateStatus::Available(avail) = g.status.clone() else { return };
    let install::InstallEligibility::Allowed(target) = avail.eligibility.clone() else { return };

    let tx = g.tx.clone();
    g.status = UpdateStatus::Downloading { version: avail.version.clone(), downloaded: 0, total: avail.asset.size };
    crate::windows::notify_all(cx);

    let pid = std::process::id();
    std::thread::Builder::new()
        .name("updater-install".into())
        .spawn(move || {
            if let Err(e) = run_install_pipeline(&avail, &target, pid, &tx) {
                log::error!("updater install failed: {e:#}");
                let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::Error {
                    message: format!("{e:#}"),
                    release_url: Some(avail.release_url.clone()),
                })));
            }
        })
        .ok();
}

fn run_install_pipeline(avail: &AvailableUpdate, target: &install::InstallTarget, current_pid: u32, tx: &UnboundedSender<Event>) -> anyhow::Result<()> {
    let staging = std::env::temp_dir().join(format!("splitgrid-update-{}-{current_pid}", avail.version));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let zip_path = staging.join("update.zip");

    let ver_dl = avail.version.clone();
    let tx_dl = tx.clone();
    if let Err(e) = install::download_and_verify(&avail.asset, &zip_path, move |downloaded, total| {
        let _ = tx_dl.unbounded_send(Event::Status(Box::new(UpdateStatus::Downloading { version: ver_dl.clone(), downloaded, total })));
    }) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::Verifying { version: avail.version.clone() })));
    if let Err(e) = install::stage_and_spawn_installer(target, &zip_path, &staging, current_pid) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let _ = tx.unbounded_send(Event::Status(Box::new(UpdateStatus::Installing { version: avail.version.clone() })));
    let _ = tx.unbounded_send(Event::ReadyToRestart);
    Ok(())
}

enum FetchError {
    NotFound,
    Other(String),
}

fn fetch_and_verify(manifest_url: &str, running_channel: UpdateChannel, target_channel: UpdateChannel) -> std::result::Result<Option<verify::VerifiedRelease>, FetchError> {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(config);

    let resp = agent
        .get(manifest_url)
        .header("User-Agent", &format!("SplitGrid-Lite/{}", verify::current_version()))
        .header("Accept", "application/json")
        .call()
        .map_err(|e| FetchError::Other(format!("Could not reach update server: {e}")))?;

    let status = resp.status().as_u16();
    if status == 404 {
        return Err(FetchError::NotFound);
    }
    if !(200..300).contains(&status) {
        return Err(FetchError::Other(format!("Update server returned HTTP {status}")));
    }

    let body = resp.into_body().read_to_string().map_err(|e| FetchError::Other(format!("Failed reading update manifest: {e}")))?;
    let manifest: verify::UpdateManifest = serde_json::from_str(&body).map_err(|e| FetchError::Other(format!("Invalid update manifest: {e}")))?;
    verify::verify_manifest_asset_for_channel(
        &manifest,
        verify::current_platform(),
        verify::current_version(),
        running_channel,
        target_channel,
        verify::RELEASE_PUBLIC_KEY_B64,
    )
    .map_err(|e| FetchError::Other(format!("{e:#}")))
}
