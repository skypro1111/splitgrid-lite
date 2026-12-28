//! Running a helper as its own launchd job in the user's GUI domain.
//!
//! macOS ends everything an app launched through LaunchServices started when
//! the app quits — setsid and a reparent to launchd don't help: the processes
//! stay in the app's job. A session daemon (and the menu-bar helper) must
//! outlive Lite, so Lite submits each as a separate job (`launchctl bootstrap
//! gui/<uid> <plist>`), the way iTerm2 runs its session servers. Jobs never
//! restart (KeepAlive false); a finished job's label is booted out by the
//! daemon itself as it exits, or swept by Lite.

use std::io;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
use std::time::Duration;

pub const LABEL_PREFIX: &str = "dev.splitgrid.lite.";

/// `dev.splitgrid.lite.ptyd.<socket stem>`.
pub fn session_label(socket: &Path) -> String {
    let stem = socket.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{LABEL_PREFIX}ptyd.{stem}")
}

pub const MENU_LABEL: &str = "dev.splitgrid.lite.sessions";

pub fn jobs_dir(data_dir: &Path) -> PathBuf {
    crate::paths::root(data_dir).join("jobs")
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

pub fn domain() -> String {
    format!("gui/{}", uid())
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The job's plist: run once at load, never restart, keep its children.
pub fn plist(label: &str, args: &[String], workdir: &Path) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    out.push_str(&format!("  <key>Label</key><string>{}</string>\n", xml(label)));
    out.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for a in args {
        out.push_str(&format!("    <string>{}</string>\n", xml(a)));
    }
    out.push_str("  </array>\n");
    out.push_str(&format!("  <key>WorkingDirectory</key><string>{}</string>\n", xml(&workdir.to_string_lossy())));
    out.push_str("  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><false/>\n  <key>AbandonProcessGroup</key><true/>\n");
    out.push_str("  <key>ProcessType</key><string>Interactive</string>\n</dict>\n</plist>\n");
    out
}

#[cfg(target_os = "macos")]
fn launchctl(args: &[&str]) -> io::Result<std::process::Output> {
    Command::new("/bin/launchctl").args(args).stdin(Stdio::null()).output()
}

#[cfg(not(target_os = "macos"))]
fn launchctl(_args: &[&str]) -> io::Result<std::process::Output> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "launchd is macOS-only"))
}

/// Whether `label` is loaded in the GUI domain.
pub fn loaded(label: &str) -> bool {
    launchctl(&["print", &format!("{}/{label}", domain())]).is_ok_and(|o| o.status.success())
}

/// Unload `label` (ends its process if it still runs). Errors are ignored: it
/// may not be loaded.
pub fn remove(label: &str) {
    let _ = launchctl(&["bootout", &format!("{}/{label}", domain())]);
}

/// Unload `label` without waiting: for a job removing itself as it exits.
pub fn remove_detached(label: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("{}/{label}", domain())])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    #[cfg(not(target_os = "macos"))]
    let _ = label;
}

/// How long to wait for a replaced job's old process to be gone, and how often to look.
const REPLACE_WAIT: Duration = Duration::from_secs(6);
const REPLACE_POLL: Duration = Duration::from_millis(20);
/// How often loading the replacement is tried again, and the pause between tries.
const REPLACE_TRIES: u32 = 5;
const REPLACE_PAUSE: Duration = Duration::from_millis(100);

/// Load a job, after its old one (if `replacing`) is gone. `bootout` only signals the old process and returns:
/// a `bootstrap` that overtakes its exit (a few milliseconds) fails with "37: Operation already in progress"
/// and the job is left unloaded (the menu-bar icon went missing on every start with a new helper). So wait
/// until the label is gone (launchd kills a process that ignores the signal after 5 s), and try the load a
/// few times. A job that replaces nothing is loaded once: its failure is a real one.
fn load_replacing(
    replacing: bool,
    mut gone: impl FnMut() -> bool,
    mut bootstrap: impl FnMut() -> io::Result<Result<(), String>>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<Result<(), String>> {
    if !replacing {
        return bootstrap();
    }
    let mut waited = Duration::ZERO;
    while waited < REPLACE_WAIT && !gone() {
        sleep(REPLACE_POLL);
        waited += REPLACE_POLL;
    }
    let mut last = bootstrap()?;
    for _ in 1..REPLACE_TRIES {
        if last.is_ok() {
            break;
        }
        sleep(REPLACE_PAUSE);
        last = bootstrap()?;
    }
    Ok(last)
}

/// Write the plist into `jobs_dir` and load it, replacing a stale job of the
/// same label. The job starts at once.
pub fn submit(jobs_dir: &Path, label: &str, args: &[String], workdir: &Path) -> io::Result<()> {
    crate::paths::ensure_private_dir(jobs_dir)?;
    let file = jobs_dir.join(format!("{label}.plist"));
    std::fs::write(&file, plist(label, args, workdir))?;
    let replacing = loaded(label);
    if replacing {
        remove(label);
    }
    let bootstrap = || {
        let out = launchctl(&["bootstrap", &domain(), &file.to_string_lossy()])?;
        Ok(if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()) })
    };
    load_replacing(replacing, || !loaded(label), bootstrap, std::thread::sleep)?.map_err(|e| io::Error::other(format!("launchctl bootstrap {label}: {e}")))
}

/// Start an already loaded job again (it ran and exited); no-op if running.
pub fn kickstart(label: &str) -> bool {
    launchctl(&["kickstart", &format!("{}/{label}", domain())]).is_ok_and(|o| o.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_escapes_and_never_restarts() {
        let p = plist("dev.splitgrid.lite.ptyd.ab", &["/a b/x".into(), "<&>".into()], Path::new("/Users/me"));
        assert!(p.contains("<string>/a b/x</string>"));
        assert!(p.contains("<string>&lt;&amp;&gt;</string>"));
        assert!(p.contains("<key>KeepAlive</key><false/>"));
        assert!(p.contains("<key>AbandonProcessGroup</key><true/>"));
        assert!(p.contains("<key>RunAtLoad</key><true/>"));
    }

    /// `load_replacing` with a label gone after `gone_after` looks and a load that fails `failures` times:
    /// the result, how often the label was looked at, how often the load was tried, and the time slept.
    fn replace(replacing: bool, gone_after: u32, failures: u32) -> (Result<(), String>, u32, u32, Duration) {
        let (mut looks, mut loads, mut slept) = (0u32, 0u32, Duration::ZERO);
        let r = load_replacing(
            replacing,
            || {
                looks += 1;
                looks > gone_after
            },
            || {
                loads += 1;
                Ok(if loads > failures { Ok(()) } else { Err("37: Operation already in progress".into()) })
            },
            |d| slept += d,
        )
        .unwrap();
        (r, looks, loads, slept)
    }

    #[test]
    fn a_new_job_is_loaded_once() {
        assert_eq!(replace(false, 0, 0), (Ok(()), 0, 1, Duration::ZERO));
        // Its failure is reported as it is, without waiting.
        assert_eq!(replace(false, 0, 9), (Err("37: Operation already in progress".into()), 0, 1, Duration::ZERO));
    }

    #[test]
    fn a_replacement_waits_for_the_old_job_to_be_gone() {
        // Gone already: one look, one load, no waiting.
        assert_eq!(replace(true, 0, 0), (Ok(()), 1, 1, Duration::ZERO));
        // Still there for three looks (the old process is exiting): the load comes after it is gone.
        assert_eq!(replace(true, 3, 0), (Ok(()), 4, 1, REPLACE_POLL * 3));
        // Never gone: the wait ends, and the load is tried anyway.
        let (r, looks, loads, slept) = replace(true, u32::MAX, 0);
        assert_eq!((r, loads, slept), (Ok(()), 1, REPLACE_WAIT));
        assert_eq!(looks, (REPLACE_WAIT.as_millis() / REPLACE_POLL.as_millis()) as u32);
    }

    #[test]
    fn a_replacement_that_fails_to_load_is_tried_again() {
        // launchd still busy with the old one for two tries.
        assert_eq!(replace(true, 0, 2), (Ok(()), 1, 3, REPLACE_PAUSE * 2));
        // It gives up after REPLACE_TRIES, with the last error.
        let (r, _, loads, slept) = replace(true, 0, u32::MAX);
        assert_eq!((r, loads, slept), (Err("37: Operation already in progress".into()), REPLACE_TRIES, REPLACE_PAUSE * (REPLACE_TRIES - 1)));
    }

    #[test]
    fn a_load_that_cannot_run_is_an_error() {
        let r = load_replacing(true, || true, || Err(io::Error::other("no launchctl")), |_| {});
        assert!(r.is_err());
    }

    #[test]
    fn labels() {
        assert_eq!(session_label(Path::new("/d/ptyd/s/34f8f26371688c3c.sock")), "dev.splitgrid.lite.ptyd.34f8f26371688c3c");
    }
}
