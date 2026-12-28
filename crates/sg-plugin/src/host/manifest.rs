//! `plugin.json`: parsing, validation and discovery of plugin folders.

use std::fmt;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::proto::PROTOCOL;

/// The manifest's file name inside a plugin folder.
pub const MANIFEST_FILE: &str = "plugin.json";

/// A validated `plugin.json`, with the folder it was loaded from. Only [`Manifest::load`] (and [`discover`]) make
/// one, so holding a `Manifest` means every check below has passed.
///
/// Unknown fields in the file are ignored.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Manifest {
    /// `[a-z0-9][a-z0-9-]{0,31}`; equals the folder name.
    pub id: String,
    /// Shown in Lite's type picker. Not empty.
    pub name: String,
    pub version: String,
    /// Equals [`PROTOCOL`].
    pub protocol: u32,
    pub description: String,
    /// 1 to 3 characters, shown in the type picker.
    pub glyph: String,
    /// `#rrggbb`, the glyph's colour.
    pub color: String,
    /// The executable, relative to the folder, as written in the file. See [`Manifest::exec_path`].
    pub exec: String,
    /// Arguments passed to the executable.
    pub args: Vec<String>,
    /// Buttons for the pane's toolbar, in order.
    pub toolbar: Vec<ToolbarItem>,
    /// Documentation of the plugin's commands, returned by the host for `help`.
    pub commands: Vec<CommandDoc>,
    /// An agent skill shipped with the plugin.
    pub skill: Option<Skill>,
    #[serde(skip)]
    dir: PathBuf,
    #[serde(skip)]
    exec_path: PathBuf,
    #[serde(skip)]
    skill_path: Option<PathBuf>,
}

/// One toolbar entry. Serializes back to the manifest's shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolbarItem {
    /// A button that sends `command` (with source `toolbar`) when clicked.
    Button {
        /// Unique within the toolbar; not empty.
        id: String,
        /// Not empty.
        label: String,
        tooltip: Option<String>,
        /// The command's argv; not empty.
        command: Vec<String>,
    },
    /// `{"separator": true}`.
    Separator,
}

impl Serialize for ToolbarItem {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            ToolbarItem::Button { id, label, tooltip, command } => {
                serde_json::json!({ "id": id, "label": label, "tooltip": tooltip, "command": command }).serialize(s)
            }
            ToolbarItem::Separator => serde_json::json!({ "separator": true }).serialize(s),
        }
    }
}

/// One documented command (`commands` in the manifest).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandDoc {
    pub name: String,
    pub usage: String,
    pub summary: String,
}

/// An agent skill shipped in the plugin folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    /// Same charset as the plugin id; `sg-<id>` by convention.
    pub name: String,
    /// The skill's markdown file, relative to the folder (same rules as `exec`). See [`Manifest::skill_path`].
    pub file: String,
}

/// Why a plugin folder was rejected. One variant per reason; `Display` gives a sentence for Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// The folder doesn't exist or isn't a directory.
    NotADirectory(PathBuf),
    /// The folder has no `plugin.json`.
    MissingManifest(PathBuf),
    /// `plugin.json` couldn't be read.
    Unreadable { path: PathBuf, error: String },
    /// `plugin.json` isn't valid JSON or misses a required field (`id`, `name`, `version`, `protocol`, `glyph`,
    /// `color`, `exec`) or has one of the wrong type.
    Parse(String),
    /// `id` doesn't match `[a-z0-9][a-z0-9-]{0,31}`.
    BadId(String),
    /// The folder's name isn't the id.
    FolderMismatch { folder: String, id: String },
    /// `protocol` isn't the one this build speaks.
    Protocol { found: u32, expected: u32 },
    /// `name` is empty.
    EmptyName,
    /// `glyph` isn't 1 to 3 characters.
    BadGlyph(String),
    /// `color` isn't `#rrggbb`.
    BadColor(String),
    /// `exec` or `skill.file` (named by `field`) is unusable.
    BadPath { field: &'static str, path: String, problem: PathProblem },
    /// `skill.name` doesn't match the id charset.
    BadSkillName(String),
    /// A toolbar entry (0-based `index`) is malformed.
    BadToolbarItem { index: usize, reason: String },
}

/// What is wrong with a path in the manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathProblem {
    Empty,
    /// It is absolute; it must be relative to the plugin folder.
    Absolute,
    /// It contains a `..` component.
    ParentComponent,
    /// It resolves (through a symlink) to somewhere outside the plugin folder.
    OutsideFolder,
    NotFound,
    /// It exists but isn't a regular file.
    NotAFile,
    /// It is a file without any execute permission bit (`exec` only).
    NotExecutable,
}

impl fmt::Display for PathProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathProblem::Empty => "is empty",
            PathProblem::Absolute => "is absolute; it must be relative to the plugin folder",
            PathProblem::ParentComponent => "contains '..'; it must stay inside the plugin folder",
            PathProblem::OutsideFolder => "resolves to a location outside the plugin folder",
            PathProblem::NotFound => "does not exist",
            PathProblem::NotAFile => "is not a regular file",
            PathProblem::NotExecutable => "is not executable",
        })
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::NotADirectory(p) => write!(f, "{} is not a directory", p.display()),
            ManifestError::MissingManifest(p) => write!(f, "{} has no {MANIFEST_FILE}", p.display()),
            ManifestError::Unreadable { path, error } => write!(f, "cannot read {}: {error}", path.display()),
            ManifestError::Parse(e) => write!(f, "invalid {MANIFEST_FILE}: {e}"),
            ManifestError::BadId(id) => write!(f, "id {id:?} must be 1-32 characters of a-z, 0-9 and '-', not starting with '-'"),
            ManifestError::FolderMismatch { folder, id } => write!(f, "the folder is named {folder:?} but the id is {id:?}; they must be equal"),
            ManifestError::Protocol { found, expected } => {
                write!(f, "the plugin speaks protocol {found}, this SplitGrid speaks protocol {expected}")
            }
            ManifestError::EmptyName => write!(f, "name is empty"),
            ManifestError::BadGlyph(g) => write!(f, "glyph {g:?} must be 1 to 3 characters"),
            ManifestError::BadColor(c) => write!(f, "color {c:?} must look like #rrggbb"),
            ManifestError::BadPath { field, path, problem } => write!(f, "{field} {path:?} {problem}"),
            ManifestError::BadSkillName(n) => write!(f, "skill name {n:?} must be 1-32 characters of a-z, 0-9 and '-', not starting with '-'"),
            ManifestError::BadToolbarItem { index, reason } => write!(f, "toolbar item {index}: {reason}"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// The file as written, before validation.
#[derive(Deserialize)]
struct RawManifest {
    id: String,
    name: String,
    version: String,
    protocol: u32,
    #[serde(default)]
    description: String,
    glyph: String,
    color: String,
    exec: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    toolbar: Vec<RawToolbarItem>,
    #[serde(default)]
    commands: Vec<CommandDoc>,
    #[serde(default)]
    skill: Option<Skill>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawToolbarItem {
    separator: bool,
    id: Option<String>,
    label: Option<String>,
    tooltip: Option<String>,
    command: Option<Vec<String>>,
}

/// True for `[a-z0-9][a-z0-9-]{0,31}`: plugin ids and skill names.
pub fn is_valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    let ok = |c: u8, first: bool| c.is_ascii_lowercase() || c.is_ascii_digit() || (!first && c == b'-');
    !b.is_empty() && b.len() <= 32 && ok(b[0], true) && b[1..].iter().all(|&c| ok(c, false))
}

fn is_hex_color(c: &str) -> bool {
    let b = c.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(u8::is_ascii_hexdigit)
}

/// Resolves `rel` inside `dir` (already canonical), refusing anything that ends up outside it.
fn resolve_inside(dir: &Path, field: &'static str, rel: &str, executable: bool) -> Result<PathBuf, ManifestError> {
    let bad = |problem| ManifestError::BadPath { field, path: rel.to_string(), problem };
    if rel.is_empty() {
        return Err(bad(PathProblem::Empty));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(bad(PathProblem::Absolute));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(bad(PathProblem::ParentComponent));
    }
    // Fails for a missing path and for a dangling symlink alike.
    let full = dir.join(p).canonicalize().map_err(|_| bad(PathProblem::NotFound))?;
    if !full.starts_with(dir) || full == dir {
        return Err(bad(PathProblem::OutsideFolder));
    }
    let meta = fs::metadata(&full).map_err(|_| bad(PathProblem::NotFound))?;
    if !meta.is_file() {
        return Err(bad(PathProblem::NotAFile));
    }
    if executable && !is_executable(&full, &meta) {
        return Err(bad(PathProblem::NotExecutable));
    }
    Ok(full)
}

#[cfg(unix)]
fn is_executable(_path: &Path, meta: &fs::Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(path: &Path, _meta: &fs::Metadata) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "exe" | "cmd" | "bat" | "com" | "ps1"))
}

impl Manifest {
    /// Reads and validates `<dir>/plugin.json`. Checks, in order: the folder, the file, JSON shape, `id`, folder
    /// name = id, `protocol`, `name`, `glyph`, `color`, `exec` (relative, no `..`, inside the folder after
    /// resolving symlinks, an existing executable file), the toolbar, and the skill (`name` charset, `file` under
    /// the same rules as `exec` minus the execute bit). The first failure is returned.
    pub fn load(dir: impl AsRef<Path>) -> Result<Manifest, ManifestError> {
        let given = dir.as_ref();
        if !given.is_dir() {
            return Err(ManifestError::NotADirectory(given.to_path_buf()));
        }
        let dir = given.canonicalize().map_err(|_| ManifestError::NotADirectory(given.to_path_buf()))?;
        let file = dir.join(MANIFEST_FILE);
        let text = match fs::read(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ManifestError::MissingManifest(given.to_path_buf())),
            Err(e) => return Err(ManifestError::Unreadable { path: file, error: e.to_string() }),
        };
        let raw: RawManifest = serde_json::from_slice(&text).map_err(|e| ManifestError::Parse(e.to_string()))?;

        if !is_valid_id(&raw.id) {
            return Err(ManifestError::BadId(raw.id));
        }
        // The name the user sees in the plugins folder, not the symlink target's.
        let folder = given.file_name().or(dir.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if folder != raw.id {
            return Err(ManifestError::FolderMismatch { folder, id: raw.id });
        }
        if raw.protocol != PROTOCOL {
            return Err(ManifestError::Protocol { found: raw.protocol, expected: PROTOCOL });
        }
        if raw.name.trim().is_empty() {
            return Err(ManifestError::EmptyName);
        }
        let glyph_len = raw.glyph.chars().count();
        if !(1..=3).contains(&glyph_len) || raw.glyph.trim().is_empty() {
            return Err(ManifestError::BadGlyph(raw.glyph));
        }
        if !is_hex_color(&raw.color) {
            return Err(ManifestError::BadColor(raw.color));
        }
        let exec_path = resolve_inside(&dir, "exec", &raw.exec, true)?;

        let mut toolbar = Vec::with_capacity(raw.toolbar.len());
        for (index, item) in raw.toolbar.into_iter().enumerate() {
            let err = |reason: &str| ManifestError::BadToolbarItem { index, reason: reason.to_string() };
            if item.separator {
                toolbar.push(ToolbarItem::Separator);
                continue;
            }
            let id = item.id.filter(|s| !s.is_empty()).ok_or_else(|| err("a button needs a non-empty \"id\""))?;
            let label = item.label.filter(|s| !s.is_empty()).ok_or_else(|| err("a button needs a non-empty \"label\""))?;
            let command = item.command.filter(|c| !c.is_empty()).ok_or_else(|| err("a button needs a non-empty \"command\" array"))?;
            if toolbar.iter().any(|t| matches!(t, ToolbarItem::Button { id: other, .. } if *other == id)) {
                return Err(err(&format!("duplicate button id {id:?}")));
            }
            toolbar.push(ToolbarItem::Button { id, label, tooltip: item.tooltip, command });
        }

        let skill_path = match &raw.skill {
            None => None,
            Some(skill) => {
                if !is_valid_id(&skill.name) {
                    return Err(ManifestError::BadSkillName(skill.name.clone()));
                }
                Some(resolve_inside(&dir, "skill.file", &skill.file, false)?)
            }
        };

        Ok(Manifest {
            id: raw.id,
            name: raw.name,
            version: raw.version,
            protocol: raw.protocol,
            description: raw.description,
            glyph: raw.glyph,
            color: raw.color,
            exec: raw.exec,
            args: raw.args,
            toolbar,
            commands: raw.commands,
            skill: raw.skill,
            dir,
            exec_path,
            skill_path,
        })
    }

    /// The plugin folder, canonical.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The executable, canonical and inside [`Manifest::dir`].
    pub fn exec_path(&self) -> &Path {
        &self.exec_path
    }

    /// The skill's file, canonical and inside [`Manifest::dir`], if the manifest declares a skill.
    pub fn skill_path(&self) -> Option<&Path> {
        self.skill_path.as_deref()
    }
}

/// A plugin folder that failed validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid {
    /// The folder as found in the plugins directory.
    pub dir: PathBuf,
    pub error: ManifestError,
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.dir.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        write!(f, "{name}: {}", self.error)
    }
}

/// Loads every plugin folder in `plugins_dir`, sorted by folder name: one entry per subdirectory (symlinked
/// folders included), skipping names that start with `.` and plain files. A missing or unreadable `plugins_dir`
/// gives an empty list.
pub fn discover(plugins_dir: impl AsRef<Path>) -> Vec<Result<Manifest, Invalid>> {
    let Ok(entries) = fs::read_dir(plugins_dir.as_ref()) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.into_iter().map(|dir| Manifest::load(&dir).map_err(|error| Invalid { dir, error })).collect()
}

#[cfg(all(test, unix))]
#[path = "manifest_tests.rs"]
mod tests;
