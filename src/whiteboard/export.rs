//! A board as a picture: the crate's vector export (`Scene::to_drawing`, text
//! already turned into outlines) written as SVG, or rasterised to PNG with
//! resvg. It draws the whole board on white, not the user's viewport.

use std::path::Path;

use gpui_whiteboard::{Font, Scene};

use crate::theme::{c, hex};

/// The longest side of an exported PNG, in pixels.
const MAX_PX: f32 = 8192.;
const BACKGROUND: u32 = 0xffffffff;
/// Ink for elements without a colour of their own (the theme's is light-on-dark).
const INK: u32 = 0x1e1e1e;

/// The board as an SVG document (images inlined), None when it's empty.
pub fn svg(scene: &Scene, dir: &Path) -> Option<String> {
    let drawing = scene.to_drawing(&Font::default(), c(hex(INK)))?;
    Some(drawing.to_svg(Some(BACKGROUND), |src| super::doc::image_data_uri(dir, src)))
}

/// The board as PNG bytes at `scale` pixels per board unit (capped at MAX_PX a side), and its size.
pub fn png(scene: &Scene, dir: &Path, scale: f32) -> Result<(Vec<u8>, u32, u32), String> {
    let svg = svg(scene, dir).ok_or("the board is empty")?;
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).map_err(|e| format!("rendering the board: {e}"))?;
    let size = tree.size();
    let scale = scale.clamp(0.1, 8.).min(MAX_PX / size.width().max(size.height()).max(1.));
    let (w, h) = ((size.width() * scale).ceil().max(1.) as u32, (size.height() * scale).ceil().max(1.) as u32);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or("the picture would be too large")?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let bytes = pixmap.encode_png().map_err(|e| format!("encoding the PNG: {e}"))?;
    Ok((bytes, w, h))
}

#[cfg(test)]
mod tests {
    use super::{png, svg};
    use gpui_whiteboard::Scene;

    #[test]
    fn a_board_exports_as_svg_and_png() {
        let dir = tempfile::tempdir().unwrap();
        assert!(svg(&Scene::default(), dir.path()).is_none());
        assert!(png(&Scene::default(), dir.path(), 2.).is_err());
        let scene = Scene::from_json(
            r#"{"elements":[{"id":0,"kind":{"rect":{"x":0,"y":0,"w":100,"h":50,"width":2}},"label":"API","fill":4278190335},
                {"id":1,"kind":{"text":{"x":0,"y":80,"content":"hello","size":18}}}]}"#,
        );
        assert_eq!(scene.elements.len(), 2);
        let text = svg(&scene, dir.path()).unwrap();
        assert!(text.starts_with("<svg") && text.contains("<path"));
        let (bytes, w, h) = png(&scene, dir.path(), 2.).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        assert!(w >= 200 && h >= 100, "{w}x{h}");
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (w, h));
    }
}
