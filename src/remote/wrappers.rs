//! The user's own commands for starting an agent: shell functions and aliases in their startup files that end up
//! running `claude`, `agy` or `codex`, directly (`ccc() ( claude --permission-mode … )`) or through another one
//! (`ппп() { ggg "$@" }`). They are offered as Remote launchers beside the agents. The files are only read, never
//! run, and are read again only when one changes.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// The startup files looked at, under the home folder.
pub const FILES: [&str; 5] = [".zshrc", ".zprofile", ".bashrc", ".bash_profile", ".bash_aliases"];
/// A file over this size is not read.
const FILE_MAX: u64 = 1024 * 1024;

/// The agent a word starts, as `agentResume.agent` names it.
fn agent_of(word: &str) -> Option<&'static str> {
    match word {
        "claude" => Some("claude"),
        "agy" => Some("agy"),
        "codex" => Some("codex"),
        _ => None,
    }
}

/// `(command, agent)` for each wrapper defined in `text` (one or more startup files, joined), sorted by command.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let defs = definitions(text);
    let mut out = BTreeMap::new();
    for name in defs.keys() {
        if agent_of(name).is_none()
            && super::launch::valid(name)
            && let Some(agent) = resolve(name, &defs, &mut HashSet::new())
        {
            out.insert(name.clone(), agent.to_owned());
        }
    }
    out.into_iter().collect()
}

/// The agent `name` ends up running: the first agent word of its body, else the first wrapper it calls that
/// leads to one.
fn resolve<'a>(name: &'a str, defs: &'a BTreeMap<String, String>, seen: &mut HashSet<&'a str>) -> Option<&'static str> {
    if !seen.insert(name) {
        return None;
    }
    let words: Vec<&str> = words(defs.get(name)?).collect();
    words.iter().find_map(|w| agent_of(w)).or_else(|| words.iter().filter(|w| defs.contains_key(**w)).find_map(|w| resolve(w, defs, seen)))
}

/// The shell words of a body, comments left out.
fn words(body: &str) -> impl Iterator<Item = &str> {
    body.lines()
        .map(|l| match l.find('#') {
            Some(i) if i == 0 || l[..i].ends_with(char::is_whitespace) => &l[..i],
            _ => l,
        })
        .flat_map(|l| l.split(|c: char| c.is_whitespace() || ";|&(){}\"'`$=".contains(c)))
        .filter(|w| !w.is_empty())
}

/// Function and alias bodies by name: `name() {…}`, `name() (…)`, `function name {…}` (on one line, or up to a
/// line that is only the closing `}` or `)` at the start), and `alias name=value`.
fn definitions(text: &str) -> BTreeMap<String, String> {
    let mut defs = BTreeMap::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start();
        i += 1;
        if let Some(rest) = line.strip_prefix("alias ") {
            for def in rest.split_whitespace() {
                if let Some((name, value)) = def.split_once('=') {
                    defs.insert(name.to_owned(), value.to_owned());
                }
            }
            // A quoted value with spaces: take the whole rest of the line for the last name.
            if let Some((name, value)) = rest.trim().split_once('=') {
                defs.insert(name.trim().to_owned(), value.to_owned());
            }
            continue;
        }
        let Some((name, after)) = function_head(line) else { continue };
        let open = after.trim_start();
        let close = match open.chars().next() {
            Some('{') => '}',
            Some('(') => ')',
            // The brace on the next line.
            None => match lines.get(i).map(|l| l.trim()) {
                Some("{") => {
                    i += 1;
                    '}'
                }
                _ => continue,
            },
            Some(_) => continue,
        };
        let first = open.get(1..).unwrap_or("");
        if first.trim_end().ends_with(close) {
            defs.insert(name, first.to_owned());
            continue;
        }
        let mut body = first.to_owned();
        while i < lines.len() {
            let l = lines[i];
            i += 1;
            if l.trim() == close.to_string() && !l.starts_with(char::is_whitespace) {
                break;
            }
            body.push('\n');
            body.push_str(l);
        }
        defs.insert(name, body);
    }
    defs
}

/// `name() rest` or `function name rest`: the name and the rest of the line.
fn function_head(line: &str) -> Option<(String, &str)> {
    if let Some(rest) = line.strip_prefix("function ") {
        let rest = rest.trim_start();
        let end = rest.find(|c: char| c.is_whitespace() || c == '(' || c == '{').unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        let after = after.trim_start().strip_prefix("()").unwrap_or(after);
        return (!name.is_empty()).then(|| (name.to_owned(), after));
    }
    let open = line.find("()")?;
    let name = line[..open].trim_end();
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| (name.to_owned(), &line[open + 2..]))
}

type Stamp = Vec<Option<(SystemTime, u64)>>;
/// The home folder, its files' stamps and what they gave.
type Cached = (PathBuf, Stamp, Vec<(String, String)>);

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// The wrappers in the startup files under `home`, read again only when one of them changed.
pub fn found(home: &Path) -> Vec<(String, String)> {
    let paths: Vec<PathBuf> = FILES.iter().map(|f| home.join(f)).collect();
    let stamp: Stamp = paths.iter().map(|p| std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())))).collect();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((h, s, list)) = cache.as_ref()
        && h == home
        && *s == stamp
    {
        return list.clone();
    }
    let text: String = paths
        .iter()
        .zip(&stamp)
        .filter(|(_, s)| s.is_some_and(|(_, len)| len <= FILE_MAX))
        .filter_map(|(p, _)| std::fs::read_to_string(p).ok())
        .collect::<Vec<_>>()
        .join("\n");
    let list = parse(&text);
    *cache = Some((home.to_path_buf(), stamp, list.clone()));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    const RC: &str = r#"
alias python=python3
alias helper='bun "/opt/tool/.claude/plugins/worker.cjs"'
alias cx='codex --full-auto'
ccc() (
    # runs claude without the gateway variables
    unset ANTHROPIC_BASE_URL
    claude --permission-mode bypassPermissions "$@"
)

ggg() {
    agy --dangerously-skip-permissions "$@"
}

ппп() {
    ggg "$@"
}

ссс() { ccc "$@"; }

function loop1 { loop2; }
function loop2 { loop1; }

notes() {
    echo "see claude.md" # not an agent
}
"#;

    #[test]
    fn finds_the_wrappers_and_the_agent_each_runs() {
        let found = parse(RC);
        let pairs: Vec<(&str, &str)> = found.iter().map(|(c, a)| (c.as_str(), a.as_str())).collect();
        assert_eq!(pairs, [("ccc", "claude"), ("cx", "codex"), ("ggg", "agy"), ("ппп", "agy"), ("ссс", "claude")]);
    }

    #[test]
    fn reads_the_files_again_only_when_they_change() {
        let dir = tempfile::tempdir().unwrap();
        assert!(found(dir.path()).is_empty());
        std::fs::write(dir.path().join(".zshrc"), "gg() { agy \"$@\"; }\n").unwrap();
        assert_eq!(found(dir.path()), [("gg".to_owned(), "agy".to_owned())]);
        std::fs::write(dir.path().join(".bashrc"), "alias cl=claude\n").unwrap();
        assert_eq!(found(dir.path()), [("cl".to_owned(), "claude".to_owned()), ("gg".to_owned(), "agy".to_owned())]);
    }
}
