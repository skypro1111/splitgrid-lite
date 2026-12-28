//! OS-specific syscalls and transport for `sg-ptyd`.

#[cfg(unix)]
mod macos;
#[cfg(unix)]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// A short name for a command line: the agent CLI, the interpreter's script,
/// else the executable's basename ("-zsh" → "zsh", `C:\...\pwsh.exe` → "pwsh"),
/// as Lite labels panes.
pub fn label(argv: &[String]) -> String {
    const AGENTS: [&str; 5] = ["claude", "codex", "cursor", "opencode", "agy"];
    const INTERPRETERS: [&str; 14] = ["node", "nodejs", "bun", "deno", "python", "python3", "ruby", "php", "npx", "pnpm", "yarn", "sh", "bash", "zsh"];
    let joined = argv.join(" ").to_lowercase();
    if let Some(agent) = AGENTS.iter().find(|a| joined.contains(*a)) {
        return (*agent).to_owned();
    }
    let base = |p: &str| -> String {
        let p = p.trim_start_matches('-');
        let b = p.rsplit(['/', '\\']).next().unwrap_or(p).trim_end_matches(':');
        b.strip_suffix(".exe").or_else(|| b.strip_suffix(".EXE")).unwrap_or(b).to_owned()
    };
    let Some(first) = argv.first() else {
        return String::new();
    };
    let exe = base(first);
    if INTERPRETERS.iter().any(|i| i.eq_ignore_ascii_case(&exe))
        && let Some(script) = argv[1..].iter().find(|a| !a.starts_with('-'))
    {
        let b = script.rsplit(['/', '\\']).next().unwrap_or(script);
        let b = [".js", ".mjs", ".cjs", ".ts", ".py", ".rb"].iter().fold(b, |b, ext| b.strip_suffix(ext).unwrap_or(b));
        if !b.is_empty() {
            return b.to_owned();
        }
    }
    exe
}
