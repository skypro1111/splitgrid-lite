//! A board on disk: `<data>/whiteboards/<board id>/board.json`, with the
//! images placed on it as files beside it.
//!
//! The board is not kept in the workspace file. Pen strokes are point lists of
//! any length, both apps rewrite the whole workspace file on every save (and
//! Electron mirrors a folder-bound workspace into the project's
//! `.splitgrid/workspace.json`), and an Electron window on the same
//! environment would save its stale copy of a board over a newer one. The
//! container only names its board: `extra.whiteboardId`.
//!
//! The scene is the crate's own serde model (`gpui_whiteboard::Scene`), stored
//! as is. It is parsed here rather than with `Scene::from_json`, which turns
//! anything it can't read into an empty board that the next save would write
//! over the real one: a board that doesn't parse is set aside instead.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_whiteboard::Scene;
use serde::{Deserialize, Serialize};

/// The container's `extra` key naming its board (and marking it as one, for a
/// build that doesn't know the `whiteboard` type and saved it as `unknown`).
pub const MARKER: &str = "whiteboardId";
const DIR: &str = "whiteboards";
const FILE: &str = "board.json";
const VERSION: u32 = 1;
/// Image files a board takes.
const IMAGE_EXTS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
const MAX_IMAGE_BYTES: u64 = 64 << 20;

/// What a board file holds: the scene, and where its toolbar was left.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Doc {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub scene: Scene,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolbar: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub toolbar_vertical: bool,
}

/// A board id is ours (`new_id`): letters, digits, `-` and `_` only, so it is a safe directory name.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The board's directory under the data dir.
pub fn board_dir(data: &Path, id: &str) -> Option<PathBuf> {
    valid_id(id).then(|| data.join(DIR).join(id))
}

/// Load a board. None of it yet: an empty one. One that doesn't parse is
/// renamed aside (its name in the error) and an empty board takes its place.
pub fn load(dir: &Path) -> (Doc, Option<String>) {
    let path = dir.join(FILE);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Doc::default(), None),
        Err(e) => return (Doc::default(), Some(format!("reading {}: {e}", path.display()))),
    };
    match serde_json::from_slice::<Doc>(&bytes) {
        Ok(mut doc) => {
            if !doc.scene.camera.zoom.is_finite() || doc.scene.camera.zoom <= 0. {
                doc.scene.camera.zoom = 1.;
            }
            (doc, None)
        }
        Err(e) => {
            let aside = dir.join(format!("{FILE}.unreadable-{}", crate::model::workspace::now_ms()));
            let kept = fs::rename(&path, &aside).is_ok();
            let note = if kept { format!("; kept as {}", aside.display()) } else { String::new() };
            (Doc::default(), Some(format!("{} doesn't parse ({e}){note}", path.display())))
        }
    }
}

pub fn save(dir: &Path, doc: &Doc) -> anyhow::Result<()> {
    fs::create_dir_all(dir)?;
    let doc = Doc { version: VERSION, ..doc.clone() };
    crate::model::store::write_atomic(&dir.join(FILE), &serde_json::to_vec(&doc)?)
}

/// An image `src` on this board: a plain file name in its directory, never a path out of it.
pub fn image_path(dir: &Path, src: &str) -> Option<PathBuf> {
    let ok = !src.is_empty() && !src.starts_with('.') && !src.contains(['/', '\\']) && src != FILE;
    ok.then(|| dir.join(src)).filter(|p| p.is_file())
}

/// Copy an image file onto the board: its `src` (named by its content, so the
/// same picture twice is one file) and its size in pixels.
pub fn import_image(dir: &Path, path: &Path) -> Result<(String, f32, f32), String> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !IMAGE_EXTS.contains(&ext.as_str()) {
        return Err(format!("{}: not an image this board takes ({})", path.display(), IMAGE_EXTS.join(", ")));
    }
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(format!("{}: larger than {} MB", path.display(), MAX_IMAGE_BYTES >> 20));
    }
    let (w, h) = image::image_dimensions(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    use sha2::Digest as _;
    let hash: String = sha2::Sha256::digest(&bytes).iter().take(10).map(|b| format!("{b:02x}")).collect();
    let src = format!("{hash}.{ext}");
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = dir.join(&src);
    if !dest.is_file() {
        crate::model::store::write_atomic(&dest, &bytes).map_err(|e| format!("{}: {e:#}", dest.display()))?;
    }
    Ok((src, w as f32, h as f32))
}

/// The board's image as a `data:` URI, for a self-contained SVG / PNG export.
pub fn image_data_uri(dir: &Path, src: &str) -> Option<String> {
    use base64::Engine as _;
    let path = image_path(dir, src)?;
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(fs::read(path).ok()?)))
}

/// A closed board goes to the Trash with its images (recoverable, like a deleted file).
pub fn discard(dir: &Path) {
    if dir.exists()
        && let Err(e) = trash::delete(dir)
    {
        log::error!("moving whiteboard {} to the Trash: {e}", dir.display());
    }
}

#[cfg(test)]
mod tests {
    use super::{Doc, board_dir, image_path, import_image, load, save, valid_id};
    use gpui_whiteboard::Scene;

    #[test]
    fn a_board_round_trips_through_its_file() {
        let data = tempfile::tempdir().unwrap();
        let dir = board_dir(data.path(), "wb-abc").unwrap();
        assert_eq!(dir, data.path().join("whiteboards/wb-abc"));
        let (empty, note) = load(&dir);
        assert!(empty.scene.elements.is_empty() && note.is_none(), "no file yet: an empty board");

        let scene = Scene::from_json(r#"{"camera":{"x":5,"y":6,"zoom":2},"elements":[{"id":3,"kind":{"rect":{"x":1,"y":2,"w":3,"h":4,"width":2}},"label":"Hi"}]}"#);
        let doc = Doc { scene, toolbar: Some([10., 20.]), toolbar_vertical: true, ..Doc::default() };
        save(&dir, &doc).unwrap();
        let (back, note) = load(&dir);
        assert!(note.is_none());
        assert_eq!(back.scene.to_json(), doc.scene.to_json());
        assert_eq!((back.toolbar, back.toolbar_vertical, back.version), (Some([10., 20.]), true, 1));
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("board.json")).unwrap()).unwrap();
        assert_eq!(raw["scene"]["elements"][0]["label"], "Hi");
        assert_eq!(raw["toolbarVertical"], true);
    }

    #[test]
    fn a_board_that_does_not_parse_is_set_aside_not_overwritten() {
        let data = tempfile::tempdir().unwrap();
        let dir = board_dir(data.path(), "wb-1").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("board.json"), br#"{"scene":{"elements":[{"id":1,"kind":{"blob":{}}}]}}"#).unwrap();
        let (doc, note) = load(&dir);
        assert!(doc.scene.elements.is_empty());
        assert!(note.unwrap().contains("doesn't parse"));
        assert!(!dir.join("board.json").exists());
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(kept.iter().any(|n| n.starts_with("board.json.unreadable-")), "{kept:?}");
    }

    #[test]
    fn ids_and_image_names_stay_inside_the_board() {
        assert!(valid_id("wb-1a_2") && !valid_id("../x") && !valid_id("a/b") && !valid_id(""));
        assert!(board_dir(std::path::Path::new("/d"), "..").is_none());
        let data = tempfile::tempdir().unwrap();
        let dir = board_dir(data.path(), "wb-2").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ok.png"), b"x").unwrap();
        std::fs::write(data.path().join("secret.png"), b"x").unwrap();
        assert!(image_path(&dir, "ok.png").is_some());
        for bad in ["../../secret.png", "/etc/passwd", ".hidden", "board.json", "missing.png", ""] {
            assert!(image_path(&dir, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn importing_an_image_copies_it_by_content() {
        let data = tempfile::tempdir().unwrap();
        let dir = board_dir(data.path(), "wb-3").unwrap();
        let src_file = data.path().join("pic.png");
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
        img.save(&src_file).unwrap();
        let (src, w, h) = import_image(&dir, &src_file).unwrap();
        assert_eq!((w, h), (4., 2.));
        assert!(src.ends_with(".png") && dir.join(&src).is_file());
        assert_eq!(import_image(&dir, &src_file).unwrap().0, src, "same picture, same file");
        assert!(super::image_data_uri(&dir, &src).unwrap().starts_with("data:image/png;base64,"));
        std::fs::write(data.path().join("notes.txt"), b"x").unwrap();
        assert!(import_image(&dir, &data.path().join("notes.txt")).is_err());
    }
}
