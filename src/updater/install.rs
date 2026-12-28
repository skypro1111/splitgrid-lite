//! Safe download, verification, extraction, and atomic self-replacement
//! for macOS (`.app` bundle) and Windows (portable / installed folder).
//!
//! macOS rules mirror `scripts/install.sh` and `CLAUDE.md`:
//! - Never overwrite a cargo dev build in `target/debug` or `target/release`.
//! - Never leave an old `.app` inside `/Applications` (LaunchServices can launch
//!   a duplicate from leftovers): the old bundle is moved to `$TMPDIR`.
//! - Always verify `codesign --verify --deep --strict` before replacing.
//! - Wait cleanly for the running Lite PID to exit (never `SIGKILL`).
//!
//! Windows rules:
//! - Never overwrite a cargo dev build in `target\debug` or `target\release`.
//! - Extract zip with strict path-traversal (`enclosed_name`) validation.
//! - If `splitgrid-ptyd.exe` is busy (persistent terminals running), rename it
//!   to `splitgrid-ptyd.exe.prev` so active ConPTY sessions survive the update.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use super::verify::{MAX_UPDATE_BYTES, PlatformAsset, copy_and_hash};

/// Whether the running executable can safely replace itself in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallEligibility {
    Allowed(InstallTarget),
    Disabled(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallTarget {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MacOsAppBundle { bundle_path: PathBuf, apps_dir: PathBuf },
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    WindowsDir { install_dir: PathBuf, exe_path: PathBuf },
}

/// Inspect the current running binary to determine whether one-click
/// in-place updates are safe and permitted.
pub fn current_eligibility() -> InstallEligibility {
    match std::env::current_exe() {
        Ok(exe) => check_eligibility_for_exe(&exe),
        Err(_) => InstallEligibility::Disabled("Could not locate running application path"),
    }
}

pub fn check_eligibility_for_exe(exe: &Path) -> InstallEligibility {
    if is_cargo_target_path(exe) {
        return InstallEligibility::Disabled("Development build — self-update is disabled");
    }
    #[cfg(target_os = "macos")]
    {
        check_macos_eligibility(exe)
    }
    #[cfg(target_os = "windows")]
    {
        check_windows_eligibility(exe)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = exe;
        InstallEligibility::Disabled("Self-update is not supported on this platform")
    }
}

fn is_cargo_target_path(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    s.contains("/target/debug/") || s.contains("/target/release/")
}

#[cfg(any(target_os = "macos", test))]
fn check_macos_eligibility(exe: &Path) -> InstallEligibility {
    let s = exe.to_string_lossy();
    if s.contains("/AppTranslocation/") || s.starts_with("/Volumes/") {
        return InstallEligibility::Disabled("Move SplitGrid Lite.app to /Applications to enable automatic updates");
    }
    // Expected: <apps_dir>/<Name>.app/Contents/MacOS/<binary>
    let Some(macos_dir) = exe.parent() else {
        return InstallEligibility::Disabled("Not running from a macOS .app bundle");
    };
    let Some(contents_dir) = macos_dir.parent() else {
        return InstallEligibility::Disabled("Not running from a macOS .app bundle");
    };
    let Some(bundle_path) = contents_dir.parent() else {
        return InstallEligibility::Disabled("Not running from a macOS .app bundle");
    };
    let valid_structure = macos_dir.file_name().and_then(|n| n.to_str()) == Some("MacOS")
        && contents_dir.file_name().and_then(|n| n.to_str()) == Some("Contents")
        && bundle_path.extension().and_then(|e| e.to_str()) == Some("app");
    if !valid_structure {
        return InstallEligibility::Disabled("Not running from a macOS .app bundle");
    }
    let Some(apps_dir) = bundle_path.parent() else {
        return InstallEligibility::Disabled("Could not determine bundle parent folder");
    };
    if !dir_is_writable(apps_dir) {
        return InstallEligibility::Disabled("Application folder is not writable — download the release manually");
    }
    InstallEligibility::Allowed(InstallTarget::MacOsAppBundle { bundle_path: bundle_path.to_path_buf(), apps_dir: apps_dir.to_path_buf() })
}

#[cfg(any(target_os = "windows", test))]
fn check_windows_eligibility(exe: &Path) -> InstallEligibility {
    let Some(install_dir) = exe.parent() else {
        return InstallEligibility::Disabled("Could not determine install directory");
    };
    if !dir_is_writable(install_dir) {
        return InstallEligibility::Disabled("Install folder requires administrator permission — download the release manually");
    }
    InstallEligibility::Allowed(InstallTarget::WindowsDir { install_dir: install_dir.to_path_buf(), exe_path: exe.to_path_buf() })
}

/// Check writability by creating and removing a tiny probe file.
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".splitgrid-update-probe-{}", std::process::id()));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Download `asset.url` to `dest_zip` via HTTPS, reporting progress and verifying SHA-256.
pub fn download_and_verify(asset: &PlatformAsset, dest_zip: &Path, on_progress: impl Fn(u64, Option<u64>)) -> Result<()> {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(10 * 60)))
        .build();
    let agent = ureq::Agent::new_with_config(config);

    let resp = agent
        .get(&asset.url)
        .header("User-Agent", &format!("SplitGrid-Lite/{}", env!("CARGO_PKG_VERSION")))
        .call()
        .with_context(|| format!("downloading {}", asset.url))?;

    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or(asset.size);
    if let Some(len) = content_len
        && len > MAX_UPDATE_BYTES
    {
        bail!("update archive exceeds maximum allowed size ({len} bytes)");
    }

    let mut file = fs::File::create(dest_zip).with_context(|| format!("create {}", dest_zip.display()))?;
    let reader = resp.into_body().into_reader();
    let mut last_report = Instant::now() - Duration::from_secs(1);
    let actual_sha = copy_and_hash(reader, &mut file, MAX_UPDATE_BYTES, |downloaded| {
        if last_report.elapsed() >= Duration::from_millis(120) {
            on_progress(downloaded, content_len);
            last_report = Instant::now();
        }
    })?;
    on_progress(content_len.unwrap_or_else(|| fs::metadata(dest_zip).map(|m| m.len()).unwrap_or(0)), content_len);

    if !actual_sha.eq_ignore_ascii_case(&asset.sha256) {
        let _ = fs::remove_file(dest_zip);
        bail!("downloaded archive checksum mismatch (expected {}, got {actual_sha})", asset.sha256);
    }
    Ok(())
}

/// Extract, verify, and spawn a detached OS swapper script that waits for `current_pid`
/// to exit, atomically replaces the installed app, and relaunches it.
///
/// After this returns `Ok(())`, the caller should quit the running app cleanly (`cx.quit()`).
pub fn stage_and_spawn_installer(target: &InstallTarget, zip_path: &Path, staging_dir: &Path, current_pid: u32) -> Result<()> {
    match target {
        #[cfg(target_os = "macos")]
        InstallTarget::MacOsAppBundle { bundle_path, apps_dir } => stage_and_spawn_macos(bundle_path, apps_dir, zip_path, staging_dir, current_pid),
        #[cfg(target_os = "windows")]
        InstallTarget::WindowsDir { install_dir, exe_path } => stage_and_spawn_windows(install_dir, exe_path, zip_path, staging_dir, current_pid),
        #[allow(unreachable_patterns)]
        _ => bail!("install target does not match host OS"),
    }
}

// ── macOS ────────────────────────────────────────────────────────────────────

#[cfg(any(target_os = "macos", test))]
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(any(target_os = "macos", test))]
fn build_macos_swap_script(extracted_app: &Path, bundle_path: &Path, apps_dir: &Path, staging_dir: &Path, current_pid: u32) -> String {
    let name = bundle_path.file_stem().and_then(|s| s.to_str()).unwrap_or("SplitGrid Lite");
    let new_app = apps_dir.join(format!("{name}.new.app"));
    format!(
        r#"#!/bin/sh
set -eu
LOG="${{TMPDIR:-/tmp}}/splitgrid-updater.log"
: >"$LOG" 2>/dev/null || LOG=/dev/null
say() {{ printf '%s updater: %s\n' "$(date '+%H:%M:%S')" "$*" >>"$LOG" 2>/dev/null || true; }}
trap '' HUP

OLD_PID={pid}
SRC={src}
DEST={dest}
NEW={new_app}
STAGING={staging}
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

say "waiting for pid $OLD_PID to exit"
waited=0
while kill -0 "$OLD_PID" 2>/dev/null; do
  if [ "$waited" -ge 150 ]; then
    say "pid $OLD_PID did not exit within 30s; aborting update"
    exit 1
  fi
  sleep 0.2
  waited=$((waited + 1))
done

OLD_DIR=$(mktemp -d "${{TMPDIR:-/tmp}}/splitgrid-lite-old.XXXXXX")
OLD="$OLD_DIR/$(basename "$DEST")"

if [ -e "$NEW" ]; then
  mv "$NEW" "$OLD_DIR/leftover.new.app"
fi

say "copying $SRC -> $NEW"
ditto "$SRC" "$NEW" || {{ rm -rf "$NEW"; say "ditto failed"; exit 1; }}
codesign --verify --deep --strict "$NEW" || {{ rm -rf "$NEW"; say "codesign failed on copy"; exit 1; }}

had_old=0
if [ -e "$DEST" ]; then
  say "moving old bundle out: $DEST -> $OLD"
  mv "$DEST" "$OLD" || {{ rm -rf "$NEW"; say "failed to move old bundle"; exit 1; }}
  had_old=1
fi

say "renaming $NEW -> $DEST"
if ! mv "$NEW" "$DEST"; then
  if [ "$had_old" = 1 ]; then
    mv "$OLD" "$DEST" || true
  fi
  rm -rf "$NEW"
  say "rename failed; rolled back"
  exit 1
fi

[ "$had_old" = 1 ] && "$LSREGISTER" -u "$OLD" 2>/dev/null || true
"$LSREGISTER" -u "$NEW" 2>/dev/null || true
"$LSREGISTER" -f "$DEST" 2>/dev/null || true

say "launching $DEST"
open "$DEST" || {{ sleep 2; open "$DEST"; }} || say "open failed"
rm -rf "$STAGING" 2>/dev/null || true
say "done"
"#,
        pid = current_pid,
        src = shell_quote(&extracted_app.to_string_lossy()),
        dest = shell_quote(&bundle_path.to_string_lossy()),
        new_app = shell_quote(&new_app.to_string_lossy()),
        staging = shell_quote(&staging_dir.to_string_lossy()),
    )
}

#[cfg(target_os = "macos")]
fn stage_and_spawn_macos(bundle_path: &Path, apps_dir: &Path, zip_path: &Path, staging_dir: &Path, current_pid: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let extracted = staging_dir.join("extracted");
    fs::create_dir_all(&extracted).context("create extraction directory")?;

    let status = Command::new("ditto")
        .arg("-xk")
        .arg(zip_path)
        .arg(&extracted)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .context("running ditto to extract update")?;
    if !status.success() {
        bail!("failed to extract update archive (ditto exited with {status})");
    }

    let extracted_app = find_app_bundle(&extracted)?;

    let verify = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&extracted_app)
        .output()
        .context("running codesign --verify")?;
    if !verify.status.success() {
        let stderr = String::from_utf8_lossy(&verify.stderr);
        bail!("downloaded app failed macOS code signature verification: {}", stderr.trim());
    }

    let script_path = staging_dir.join("apply-update.sh");
    let script = build_macos_swap_script(&extracted_app, bundle_path, apps_dir, staging_dir, current_pid);
    fs::write(&script_path, script).context("write update helper script")?;
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700)).context("chmod update helper script")?;

    let mut cmd = Command::new("/bin/sh");
    cmd.arg(&script_path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Detach into its own session so it survives when Lite exits cleanly.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().context("spawning detached macOS update helper")?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn find_app_bundle(extracted: &Path) -> Result<PathBuf> {
    let preferred = extracted.join("SplitGrid Lite.app");
    if preferred.is_dir() {
        return Ok(preferred);
    }
    let mut apps: Vec<PathBuf> = fs::read_dir(extracted)
        .context("reading extracted update directory")?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.extension().and_then(|e| e.to_str()) == Some("app"))
        .collect();
    if apps.len() == 1 {
        return Ok(apps.remove(0));
    }
    bail!("update archive did not contain a SplitGrid Lite.app bundle");
}

// ── Windows ──────────────────────────────────────────────────────────────────

#[cfg(any(target_os = "windows", test))]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(any(target_os = "windows", test))]
fn build_windows_swap_script(extracted_root: &Path, install_dir: &Path, exe_path: &Path, staging_dir: &Path, current_pid: u32) -> String {
    format!(
        r#"$ErrorActionPreference = 'Stop'
$Log = Join-Path $env:TEMP 'splitgrid-updater.log'
function Say($msg) {{
    Add-Content -Path $Log -Value ("$(Get-Date -Format 'HH:mm:ss') updater: $msg") -ErrorAction SilentlyContinue
}}
"" | Set-Content -Path $Log -ErrorAction SilentlyContinue

$OldPid = {pid}
$Src = {src}
$Dest = {dest}
$Exe = {exe}
$Staging = {staging}

Say "waiting for pid $OldPid to exit"
for ($i = 0; $i -lt 150; $i++) {{
    if (-not (Get-Process -Id $OldPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 200
}}
if (Get-Process -Id $OldPid -ErrorAction SilentlyContinue) {{
    Say "pid $OldPid still running after 30s; aborting"
    exit 1
}}
Start-Sleep -Milliseconds 300

$Backup = Join-Path $env:TEMP ("splitgrid-lite-old-$OldPid")
New-Item -ItemType Directory -Path $Backup -Force | Out-Null

# Clean any stale renamed ptyd from an earlier update
Get-ChildItem -Path $Dest -Filter '*.prev' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

Say "installing from $Src into $Dest"
foreach ($item in Get-ChildItem -Path $Src) {{
    $target = Join-Path $Dest $item.Name
    if (Test-Path $target) {{
        $bak = Join-Path $Backup $item.Name
        try {{
            Move-Item -Path $target -Destination $bak -Force
        }} catch {{
            # Running splitgrid-ptyd.exe holds persistent ConPTY terminals: rename it aside
            # (Windows permits renaming a running .exe) so terminals stay alive.
            $prev = "$target.prev"
            Say "moving busy file aside: $target -> $prev"
            Move-Item -Path $target -Destination $prev -Force
        }}
    }}
    Copy-Item -Path $item.FullName -Destination $target -Recurse -Force
}}

Say "launching $Exe"
Start-Process -FilePath $Exe -WorkingDirectory $Dest
Remove-Item -Path $Staging -Recurse -Force -ErrorAction SilentlyContinue
Say "done"
"#,
        pid = current_pid,
        src = ps_quote(&extracted_root.to_string_lossy()),
        dest = ps_quote(&install_dir.to_string_lossy()),
        exe = ps_quote(&exe_path.to_string_lossy()),
        staging = ps_quote(&staging_dir.to_string_lossy()),
    )
}

#[cfg(target_os = "windows")]
fn stage_and_spawn_windows(install_dir: &Path, exe_path: &Path, zip_path: &Path, staging_dir: &Path, current_pid: u32) -> Result<()> {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let extracted = staging_dir.join("extracted");
    fs::create_dir_all(&extracted).context("create extraction directory")?;
    extract_zip_safely(zip_path, &extracted)?;

    let exe_name = exe_path.file_name().and_then(|n| n.to_str()).unwrap_or("SplitGrid Lite.exe");
    let extracted_root = find_windows_extracted_root(&extracted, exe_name)?;

    let script_path = staging_dir.join("apply-update.ps1");
    let script = build_windows_swap_script(&extracted_root, install_dir, exe_path, staging_dir, current_pid);
    fs::write(&script_path, script).context("write Windows update helper script")?;

    Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .context("spawning detached Windows update helper")?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn extract_zip_safely(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(zip_path).with_context(|| format!("open {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("opening update zip archive")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).context("reading zip entry")?;
        let Some(rel) = entry.enclosed_name() else {
            bail!("update archive contains unsafe path traversal entry");
        };
        let out_path = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = fs::File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
fn find_windows_extracted_root(extracted: &Path, exe_name: &str) -> Result<PathBuf> {
    if extracted.join(exe_name).is_file() || extracted.join("SplitGrid Lite.exe").is_file() {
        return Ok(extracted.to_path_buf());
    }
    // Tolerate a single top-level wrapper directory inside the zip.
    let entries: Vec<PathBuf> = fs::read_dir(extracted)
        .context("reading extracted update directory")?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    if entries.len() == 1 && entries[0].is_dir() && (entries[0].join(exe_name).is_file() || entries[0].join("SplitGrid Lite.exe").is_file()) {
        return Ok(entries[0].clone());
    }
    bail!("update archive did not contain {exe_name}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_cargo_target_builds() {
        assert!(matches!(
            check_eligibility_for_exe(Path::new("/Users/dev/splitgrid-rs/target/debug/splitgrid")),
            InstallEligibility::Disabled(_)
        ));
        assert!(matches!(
            check_eligibility_for_exe(Path::new(r"C:\repo\splitgrid-rs\target\release\splitgrid.exe")),
            InstallEligibility::Disabled(_)
        ));
    }

    #[test]
    fn macos_eligibility_checks_bundle_and_translocation() {
        assert!(matches!(
            check_macos_eligibility(Path::new("/private/var/folders/x/AppTranslocation/abc/d/SplitGrid Lite.app/Contents/MacOS/splitgrid")),
            InstallEligibility::Disabled(_)
        ));
        assert!(matches!(
            check_macos_eligibility(Path::new("/Volumes/SplitGrid/SplitGrid Lite.app/Contents/MacOS/splitgrid")),
            InstallEligibility::Disabled(_)
        ));

        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("SplitGrid Lite.app/Contents/MacOS/splitgrid");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"bin").unwrap();

        assert_eq!(
            check_macos_eligibility(&exe),
            InstallEligibility::Allowed(InstallTarget::MacOsAppBundle {
                bundle_path: tmp.path().join("SplitGrid Lite.app"),
                apps_dir: tmp.path().to_path_buf(),
            })
        );
    }

    #[test]
    fn windows_eligibility_and_extracted_root() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("SplitGrid Lite.exe");
        fs::write(&exe, b"mz").unwrap();
        assert_eq!(
            check_windows_eligibility(&exe),
            InstallEligibility::Allowed(InstallTarget::WindowsDir { install_dir: tmp.path().to_path_buf(), exe_path: exe })
        );

        let flat = tempfile::tempdir().unwrap();
        fs::write(flat.path().join("SplitGrid Lite.exe"), b"mz").unwrap();
        assert_eq!(find_windows_extracted_root(flat.path(), "SplitGrid Lite.exe").unwrap(), flat.path());

        let nested = tempfile::tempdir().unwrap();
        let sub = nested.path().join("SplitGrid-Lite-0.3.0-windows-x64");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("SplitGrid Lite.exe"), b"mz").unwrap();
        assert_eq!(find_windows_extracted_root(nested.path(), "SplitGrid Lite.exe").unwrap(), sub);
    }

    #[test]
    fn quoting_handles_spaces_and_single_quotes() {
        assert_eq!(shell_quote("/Users/a b/o'reilly/SplitGrid Lite.app"), r"'/Users/a b/o'\''reilly/SplitGrid Lite.app'");
        assert_eq!(ps_quote(r"C:\My Drive\O'Brien\SplitGrid Lite.exe"), r"'C:\My Drive\O''Brien\SplitGrid Lite.exe'");
    }

    #[test]
    fn macos_and_windows_scripts_contain_safety_guards() {
        let mac = build_macos_swap_script(
            Path::new("/tmp/stage/extracted/SplitGrid Lite.app"),
            Path::new("/Applications/SplitGrid Lite.app"),
            Path::new("/Applications"),
            Path::new("/tmp/stage"),
            4242,
        );
        assert!(mac.contains("OLD_PID=4242"));
        assert!(mac.contains("codesign --verify --deep --strict"));
        assert!(mac.contains("splitgrid-lite-old.XXXXXX"));
        assert!(mac.contains("lsregister"));

        let win = build_windows_swap_script(
            Path::new(r"C:\Temp\stage\extracted"),
            Path::new(r"C:\Program Files\SplitGrid Lite"),
            Path::new(r"C:\Program Files\SplitGrid Lite\SplitGrid Lite.exe"),
            Path::new(r"C:\Temp\stage"),
            4242,
        );
        assert!(win.contains("$OldPid = 4242"));
        assert!(win.contains("$target.prev"));
        assert!(win.contains("Start-Process"));
    }

    #[test]
    fn find_app_bundle_prefers_splitgrid_lite() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("SplitGrid Lite.app");
        fs::create_dir_all(&app).unwrap();
        assert_eq!(find_app_bundle(tmp.path()).unwrap(), app);
    }
}
