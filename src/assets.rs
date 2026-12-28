//! Assets: SplitGrid's own icons (copied from the Electron app's SVGs, so they
//! match) first, then gpui-kit's icon set for its components.

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("sg/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*
        ];
    };
}

icons!(
    "activity",
    "checklist",
    "chevron-down",
    "chevron-right",
    "commands",
    "compress",
    "expand",
    "folder",
    "light-close",
    "light-collapse",
    "light-unzoom",
    "light-zoom",
    "folder-open",
    "gear",
    "logo",
    "menu-new",
    "menu-open",
    "menu-recent",
    "new-file",
    "new-folder",
    "notes",
    "plus-square",
    "ports",
    "processes",
    "prompts",
    "reconnect",
    "refresh",
    "sidebar",
    "split-down",
    "split-right",
    "sql-arrow-right",
    "sql-column",
    "sql-database",
    "sql-function",
    "sql-index",
    "sql-key",
    "sql-link",
    "sql-schema",
    "sql-sequence",
    "sql-table",
    "sql-view",
    "tray-in",
    "tray-out",
);

/// Inline SVGs embedded directly in Rust so Lite icons need no extra asset file.
const INLINE_ICONS: &[(&str, &[u8])] = &[
    (
        "sg/bell.svg",
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.268 21a2 2 0 0 0 3.464 0"/><path d="M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"/></svg>"#,
    ),
    (
        "sg/bell-off.svg",
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.268 21a2 2 0 0 0 3.464 0"/><path d="M17 17H4a1 1 0 0 1-.74-1.673C4.59 13.956 6 12.499 6 8a6 6 0 0 1 .258-1.742"/><path d="m2 2 20 20"/><path d="M8.668 3.01A6 6 0 0 1 18 8c0 2.687.77 4.653 1.707 6.05"/></svg>"#,
    ),
    (
        "sg/update.svg",
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m16 12-4-4-4 4"/><path d="M12 16V8"/></svg>"#,
    ),
];

/// Path of one of our icons, for `svg().path(..)`.
pub fn icon(name: &str) -> SharedString {
    format!("sg/{name}.svg").into()
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().chain(INLINE_ICONS.iter()).find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = ICONS.iter().chain(INLINE_ICONS.iter()).filter(|(p, _)| p.starts_with(path)).map(|(p, _)| (*p).into()).collect();
        out.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_icons_load_and_parse() {
        for (path, bytes) in ICONS.iter().chain(INLINE_ICONS.iter()) {
            assert!(Assets.load(path).unwrap().is_some(), "{path}");
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(text.starts_with("<svg") && text.contains("viewBox"), "{path} is an svg");
        }
        assert_eq!(icon("gear"), "sg/gear.svg");
        assert_eq!(icon("bell"), "sg/bell.svg");
        assert_eq!(icon("bell-off"), "sg/bell-off.svg");
    }
}
