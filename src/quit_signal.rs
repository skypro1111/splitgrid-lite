//! SIGTERM and SIGINT quit the way a normal quit does: gpui's quit path, so every
//! `on_app_quit` handler runs (environments flushed, the open windows saved), with no question
//! asked. `scripts/install.sh --restart` relies on it.
//!
//! The handler does nothing but write the signal number to a pipe (write(2) is
//! async-signal-safe); a thread reads the pipe and hands the signal to the gpui main thread,
//! which calls `cx.quit()`. A second signal while the first quit is under way ends the process
//! the default way, so a wedged app can still be stopped without SIGKILL.
//!
//! Handlers, not a blocked mask + sigwait: a blocked mask is inherited across fork/exec, so
//! every shell, the PTY daemon and plugins would start with SIGINT and SIGTERM blocked; caught
//! signals go back to their default on exec. Both pipe ends are close-on-exec.

#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::io::{self, Read as _};
#[cfg(unix)]
use std::os::fd::FromRawFd as _;
#[cfg(unix)]
use std::sync::atomic::{AtomicI32, Ordering};

#[cfg(unix)]
use futures::StreamExt as _;
use gpui_kit::App;

/// The pipe's write end, for the handler (-1: not installed).
#[cfg(unix)]
static WRITE_FD: AtomicI32 = AtomicI32::new(-1);

#[cfg(unix)]
extern "C" fn on_signal(sig: libc::c_int) {
    let fd = WRITE_FD.load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    let byte = sig as u8;
    // SAFETY: errno access and write(2) are async-signal-safe; errno is put back so the
    // interrupted code doesn't see ours. A full pipe (nonblocking) drops the byte: a quit is
    // already queued then.
    unsafe {
        let errno = *libc::__error();
        libc::write(fd, (&byte as *const u8).cast(), 1);
        *libc::__error() = errno;
    }
}

/// Catch `signals` into a new pipe; returns its read end, one byte (the signal number) per signal.
#[cfg(unix)]
fn install(signals: &[libc::c_int]) -> io::Result<File> {
    let mut fds = [0; 2];
    // SAFETY: plain libc calls on descriptors this function owns.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        libc::fcntl(fds[1], libc::F_SETFL, libc::fcntl(fds[1], libc::F_GETFL) | libc::O_NONBLOCK);
        WRITE_FD.store(fds[1], Ordering::SeqCst);
        for &sig in signals {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(sig, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(File::from_raw_fd(fds[0]))
    }
}

/// What the `n`th signal (from 1) does.
#[derive(Debug, PartialEq)]
enum Action {
    Quit,
    /// The quit asked for earlier hasn't finished: die as if never caught.
    Die,
}

fn action(n: usize) -> Action {
    if n <= 1 { Action::Quit } else { Action::Die }
}

/// Quit gracefully on SIGTERM/SIGINT (macOS) or console ctrl events (Windows).
#[cfg(windows)]
pub fn listen(cx: &mut App) {
    crate::platform::listen_quit_signal(cx);
}

/// Quit gracefully on SIGTERM and SIGINT (call once, from the gpui app's startup).
#[cfg(unix)]
pub fn listen(cx: &mut App) {
    let mut pipe = match install(&[libc::SIGTERM, libc::SIGINT]) {
        Ok(p) => p,
        Err(e) => {
            log::error!("catching SIGTERM/SIGINT: {e}");
            return;
        }
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<i32>();
    let spawned = std::thread::Builder::new().name("quit-signal".into()).spawn(move || {
        let mut count = 0;
        let mut byte = [0u8; 1];
        while let Ok(1) = pipe.read(&mut byte) {
            count += 1;
            let sig = byte[0] as libc::c_int;
            if action(count) == Action::Die || tx.unbounded_send(sig).is_err() {
                // SAFETY: back to the default action, then raise it: the process ends as
                // an uncaught signal would end it.
                unsafe {
                    libc::signal(sig, libc::SIG_DFL);
                    libc::raise(sig);
                }
            }
        }
    });
    if let Err(e) = spawned {
        log::error!("starting the quit-signal thread: {e}");
        return;
    }
    cx.spawn(async move |cx| {
        while let Some(sig) = rx.next().await {
            log::info!("signal {sig}: quitting");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Action, action};

    #[test]
    fn second_signal_dies() {
        assert_eq!(action(1), Action::Quit);
        assert_eq!(action(2), Action::Die);
        assert_eq!(action(5), Action::Die);
    }

    #[cfg(unix)]
    #[test]
    fn a_caught_signal_arrives_on_the_pipe() {
        use super::install;
        use std::io::Read as _;
        // SIGUSR2, not SIGTERM: the test harness's own process must not be told to quit.
        let mut pipe = install(&[libc::SIGUSR2]).expect("install");
        // SAFETY: raising a signal this process now catches.
        assert_eq!(unsafe { libc::raise(libc::SIGUSR2) }, 0);
        let mut byte = [0u8; 1];
        pipe.read_exact(&mut byte).unwrap();
        assert_eq!(byte[0] as libc::c_int, libc::SIGUSR2);
        // SAFETY: as above; the descriptors are close-on-exec.
        let flags = unsafe { libc::fcntl(super::WRITE_FD.load(std::sync::atomic::Ordering::SeqCst), libc::F_GETFD) };
        assert_ne!(flags & libc::FD_CLOEXEC, 0);
    }
}
