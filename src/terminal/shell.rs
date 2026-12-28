//! Windows terminal shell selection (`PowerShell`, `CMD`, `WSL bash`), WSL distro
//! discovery (`wsl.exe -l -q`), and bidirectional Windows ↔ WSL path translation.
//!
//! Pure logic is compiled on all platforms so unit tests run everywhere (macOS and Windows).

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::path::{Path, PathBuf};

use crate::model::store::WindowsTerminalShell;

/// Resolved program + argv for launching a local terminal shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl ShellCommand {
    pub fn into_argv(self) -> Vec<String> {
        let mut out = Vec::with_capacity(1 + self.args.len());
        out.push(self.program);
        out.extend(self.args);
        out
    }

    pub fn into_tty_shell(self) -> alacritty_terminal::tty::Shell {
        alacritty_terminal::tty::Shell::new(self.program, self.args)
    }
}

/// Resolve the Windows shell command given the chosen shell, optional WSL distro,
/// and optional working directory.
pub fn resolve_windows_shell(shell: WindowsTerminalShell, distro: Option<&str>, cwd: Option<&Path>) -> ShellCommand {
    let has_pwsh = find_on_path("pwsh.exe").is_some();
    let comspec = std::env::var("COMSPEC").ok().filter(|s| !s.trim().is_empty());
    resolve_windows_shell_with(shell, distro, cwd, has_pwsh, comspec.as_deref())
}

/// Pure, testable core of [`resolve_windows_shell`].
pub fn resolve_windows_shell_with(
    shell: WindowsTerminalShell,
    distro: Option<&str>,
    cwd: Option<&Path>,
    has_pwsh: bool,
    comspec: Option<&str>,
) -> ShellCommand {
    match shell {
        WindowsTerminalShell::PowerShell => ShellCommand {
            program: if has_pwsh { "pwsh.exe".into() } else { "powershell.exe".into() },
            args: vec!["-NoLogo".into()],
        },
        WindowsTerminalShell::Cmd => ShellCommand {
            program: comspec.filter(|s| !s.trim().is_empty()).unwrap_or("cmd.exe").to_owned(),
            args: Vec::new(),
        },
        WindowsTerminalShell::Wsl => {
            let mut args = Vec::new();
            if let Some(d) = distro.map(str::trim).filter(|s| !s.is_empty()) {
                args.push("-d".into());
                args.push(d.to_owned());
            }
            if let Some(dir) = cwd {
                let raw = dir.to_string_lossy();
                if !raw.is_empty() {
                    args.push("--cd".into());
                    args.push(windows_to_wsl_path(&raw));
                }
            }
            ShellCommand { program: "wsl.exe".into(), args }
        }
    }
}

/// Look up an executable name on `PATH`.
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Parse the raw bytes emitted by `wsl.exe -l -q`.
///
/// Windows `wsl.exe` writes UTF-16LE (often with a `FF FE` BOM and `\r\n` endings),
/// though newer builds with `WSL_UTF8=1` emit UTF-8. Handles both cleanly, strips
/// NUL bytes and whitespace, and drops empty lines.
pub fn parse_wsl_list_output(raw: &[u8]) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    let text = if raw.starts_with(&[0xFF, 0xFE]) {
        decode_utf16_le(&raw[2..])
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        decode_utf16_be(&raw[2..])
    } else if looks_like_utf16_le(raw) {
        decode_utf16_le(raw)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };
    text.lines()
        .map(|l| l.trim_matches(|c: char| c == '\0' || c == '\u{FEFF}' || c.is_whitespace()))
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn looks_like_utf16_le(raw: &[u8]) -> bool {
    raw.len() >= 2 && raw.len().is_multiple_of(2) && raw.iter().skip(1).step_by(2).any(|&b| b == 0)
}

fn decode_utf16_le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units)
}

fn decode_utf16_be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    String::from_utf16_lossy(&units)
}

/// Query installed WSL distributions via `wsl.exe -l -q`. Returns empty on non-Windows or if WSL isn't installed.
pub fn list_wsl_distros() -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(out) = Command::new("wsl.exe")
            .args(["-l", "-q"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        parse_wsl_list_output(&out.stdout)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Convert a Windows path to its WSL mount path:
/// - `C:\Users\me\repo` → `/mnt/c/Users/me/repo`
/// - `\\?\D:\work` → `/mnt/d/work`
/// - `\\wsl.localhost\Ubuntu\home\me` or `\\wsl$\Ubuntu\home\me` → `/home/me`
/// - Already POSIX (`/home/me`) → unchanged.
pub fn windows_to_wsl_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    // UNC WSL paths: \\wsl.localhost\<distro>\... or \\wsl$\<distro>\...
    for prefix in [r"\\wsl.localhost\", r"\\wsl$\"] {
        if stripped.len() >= prefix.len() && stripped[..prefix.len()].eq_ignore_ascii_case(prefix) {
            let after = &stripped[prefix.len()..];
            if let Some((_, rest)) = after.split_once(['\\', '/']) {
                let posix = rest.replace('\\', "/");
                return format!("/{}", posix.trim_start_matches('/'));
            }
            return "/".into();
        }
    }
    // Drive letter path: C:\... or C:/... or C:
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = stripped[2..].replace('\\', "/");
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            return format!("/mnt/{drive}");
        }
        return format!("/mnt/{drive}/{rest}");
    }
    stripped.replace('\\', "/")
}

/// Convert a WSL POSIX path back to a Windows path:
/// - `/mnt/c/Users/me/repo` → `C:\Users\me\repo`
/// - `/mnt/d` or `/mnt/d/` → `D:\`
/// - `/home/me/proj` with `distro = Some("Ubuntu")` → `\\wsl.localhost\Ubuntu\home\me\proj`
pub fn wsl_to_windows_path(path: &str, distro: Option<&str>) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(after_mnt) = trimmed.strip_prefix("/mnt/") {
        let mut chars = after_mnt.chars();
        if let Some(drive) = chars.next()
            && drive.is_ascii_alphabetic()
        {
            let rest = chars.as_str();
            if rest.is_empty() || rest == "/" {
                return format!("{}:\\", drive.to_ascii_uppercase());
            }
            if let Some(sub) = rest.strip_prefix('/') {
                let win_sub = sub.replace('/', "\\");
                return format!("{}:\\{win_sub}", drive.to_ascii_uppercase());
            }
        }
    }
    if let Some(sub) = trimmed.strip_prefix('/')
        && let Some(d) = distro.map(str::trim).filter(|s| !s.is_empty())
    {
        let win_sub = sub.replace('/', "\\");
        if win_sub.is_empty() {
            return format!(r"\\wsl.localhost\{d}");
        }
        return format!(r"\\wsl.localhost\{d}\{win_sub}");
    }
    trimmed.to_owned()
}

/// The shell command to pass to `alacritty_terminal::tty::Options` / `sg_ptyd::SpawnSpec`
/// for a new local terminal. Returns `None` on macOS (uses the user's login shell) and
/// `Some(ShellCommand)` on Windows using `NativeSettings`.
pub fn configured_shell(cwd: Option<&Path>) -> Option<ShellCommand> {
    #[cfg(target_os = "windows")]
    {
        let dir = crate::platform::app_support_dir("SplitGrid");
        let settings = crate::model::store::Store::open(dir).ok().map(|s| s.settings()).unwrap_or_default();
        Some(resolve_windows_shell(settings.windows_terminal_shell, settings.windows_wsl_distro.as_deref(), cwd))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cwd;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_powershell_cmd_and_wsl() {
        let ps7 = resolve_windows_shell_with(WindowsTerminalShell::PowerShell, None, None, true, None);
        assert_eq!(ps7, ShellCommand { program: "pwsh.exe".into(), args: vec!["-NoLogo".into()] });

        let ps5 = resolve_windows_shell_with(WindowsTerminalShell::PowerShell, None, None, false, None);
        assert_eq!(ps5, ShellCommand { program: "powershell.exe".into(), args: vec!["-NoLogo".into()] });

        let cmd = resolve_windows_shell_with(WindowsTerminalShell::Cmd, None, None, false, Some(r"C:\Windows\system32\cmd.exe"));
        assert_eq!(cmd, ShellCommand { program: r"C:\Windows\system32\cmd.exe".into(), args: vec![] });

        let cmd_fallback = resolve_windows_shell_with(WindowsTerminalShell::Cmd, None, None, false, Some(""));
        assert_eq!(cmd_fallback, ShellCommand { program: "cmd.exe".into(), args: vec![] });

        let wsl = resolve_windows_shell_with(WindowsTerminalShell::Wsl, Some("Ubuntu-24.04"), Some(Path::new(r"C:\Users\me\repo")), false, None);
        assert_eq!(wsl, ShellCommand { program: "wsl.exe".into(), args: vec!["-d".into(), "Ubuntu-24.04".into(), "--cd".into(), "/mnt/c/Users/me/repo".into()] });

        let wsl_default = resolve_windows_shell_with(WindowsTerminalShell::Wsl, None, None, false, None);
        assert_eq!(wsl_default, ShellCommand { program: "wsl.exe".into(), args: vec![] });
    }

    #[test]
    fn parses_utf16le_bom_and_utf8_wsl_list_output() {
        // UTF-16LE with BOM, CRLF, trailing blank lines, and NUL bytes.
        let mut raw = vec![0xFFu8, 0xFE];
        for ch in "Ubuntu-24.04\r\nDebian\r\n  \r\n".encode_utf16() {
            raw.extend_from_slice(&ch.to_le_bytes());
        }
        assert_eq!(parse_wsl_list_output(&raw), vec!["Ubuntu-24.04", "Debian"]);

        // UTF-16LE without BOM.
        let mut raw_nobom = Vec::new();
        for ch in "Ubuntu\r\ndocker-desktop\r\n".encode_utf16() {
            raw_nobom.extend_from_slice(&ch.to_le_bytes());
        }
        assert_eq!(parse_wsl_list_output(&raw_nobom), vec!["Ubuntu", "docker-desktop"]);

        // Plain UTF-8.
        assert_eq!(parse_wsl_list_output(b"Ubuntu\nAlpine\n\n"), vec!["Ubuntu", "Alpine"]);
        assert!(parse_wsl_list_output(b"").is_empty());
    }

    #[test]
    fn translates_windows_and_wsl_paths() {
        assert_eq!(windows_to_wsl_path(r"C:\Users\me\repo"), "/mnt/c/Users/me/repo");
        assert_eq!(windows_to_wsl_path(r"D:\"), "/mnt/d");
        assert_eq!(windows_to_wsl_path(r"\\?\C:\Dev\app"), "/mnt/c/Dev/app");
        assert_eq!(windows_to_wsl_path(r"\\wsl.localhost\Ubuntu\home\me\proj"), "/home/me/proj");
        assert_eq!(windows_to_wsl_path(r"\\wsl$\Debian\etc"), "/etc");
        assert_eq!(windows_to_wsl_path("/home/me/proj"), "/home/me/proj");

        assert_eq!(wsl_to_windows_path("/mnt/c/Users/me/repo", None), r"C:\Users\me\repo");
        assert_eq!(wsl_to_windows_path("/mnt/d", None), r"D:\");
        assert_eq!(wsl_to_windows_path("/mnt/d/", None), r"D:\");
        assert_eq!(wsl_to_windows_path("/home/me/proj", Some("Ubuntu")), r"\\wsl.localhost\Ubuntu\home\me\proj");
        assert_eq!(wsl_to_windows_path("/home/me/proj", None), "/home/me/proj");
    }
}
