//! The pure parts of a plugin pane: gpui input → protocol messages, where a frame goes in the body, the cursor,
//! Lite's colours for `init`, and the PNG of a frame. No gpui state, so all of it is unit-tested.

use gpui_kit::{Bounds, CursorStyle, Modifiers, MouseButton, Pixels, Point, RenderImage, Rgba, ScrollDelta, point, px, size};
use sg_plugin::proto;

/// gpui's modifier keys → the protocol's (⌘ is `cmd`).
pub fn modifiers(m: &Modifiers) -> proto::Modifiers {
    proto::Modifiers { shift: m.shift, ctrl: m.control, alt: m.alt, cmd: m.platform }
}

pub fn button(b: MouseButton) -> proto::MouseButton {
    match b {
        MouseButton::Left => proto::MouseButton::Left,
        MouseButton::Right => proto::MouseButton::Right,
        MouseButton::Middle => proto::MouseButton::Middle,
        MouseButton::Navigate(_) => proto::MouseButton::None,
    }
}

/// A window position → logical px from the body's top-left (may be negative or past the body during a drag).
pub fn local(position: Point<Pixels>, origin: Point<Pixels>) -> (f32, f32) {
    (f32::from(position.x - origin.x), f32::from(position.y - origin.y))
}

/// Logical px per line for wheels that scroll by lines.
pub const SCROLL_LINE: f32 = 16.;

/// gpui's scroll delta → the protocol's `dx`, `dy` in logical px.
///
/// gpui reports how far the *content* moves: turning the wheel towards the user (reading further down) gives a
/// negative `y` (the terminal treats positive `y` as wheel-up). The protocol's positive `dy` is the wheel
/// towards the user, so both axes flip.
pub fn scroll(delta: &ScrollDelta) -> (f32, f32) {
    let d = delta.pixel_delta(px(SCROLL_LINE));
    (-f32::from(d.x), -f32::from(d.y))
}

/// gpui's key name → the protocol's: lower case, and gpui's names are already the protocol's (`enter`, `escape`,
/// `tab`, `backspace`, `delete`, `space`, arrows, `home`, `end`, `pageup`, `pagedown`, `f1`…).
pub fn key_name(key: &str) -> String {
    key.to_lowercase()
}

/// What a key types, for the protocol's `text`: nothing with ⌘ or ⌃ held (shortcuts, control keys) and nothing
/// that is a control character (Enter, Tab, Escape are keys, not text).
pub fn typed_text(key_char: Option<&str>, m: &Modifiers) -> Option<String> {
    if m.platform || m.control {
        return None;
    }
    key_char.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(str::to_owned)
}

pub fn cursor(style: proto::CursorStyle) -> CursorStyle {
    match style {
        proto::CursorStyle::Default => CursorStyle::Arrow,
        proto::CursorStyle::Pointer => CursorStyle::PointingHand,
        proto::CursorStyle::Grab => CursorStyle::OpenHand,
        proto::CursorStyle::Grabbing => CursorStyle::ClosedHand,
        proto::CursorStyle::Crosshair => CursorStyle::Crosshair,
        proto::CursorStyle::Text => CursorStyle::IBeam,
    }
}

/// Where a `w`×`h` frame goes in `area`: as large as fits, aspect ratio kept, centred (CSS `object-fit: contain`).
pub fn fit_contain(w: u32, h: u32, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
    if w == 0 || h == 0 || aw <= 0. || ah <= 0. {
        return Bounds { origin: area.origin, size: size(px(0.), px(0.)) };
    }
    let scale = (aw / w as f32).min(ah / h as f32);
    let (fw, fh) = (w as f32 * scale, h as f32 * scale);
    let origin = point(area.origin.x + px((aw - fw) / 2.), area.origin.y + px((ah - fh) / 2.));
    Bounds { origin, size: size(px(fw), px(fh)) }
}

/// `#rrggbb` of a colour (alpha ignored), for the plugin's `init.theme`.
pub fn hex_color(c: Rgba) -> String {
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

/// A manifest's `#rrggbb` (validated by the manifest already); None for anything else.
pub fn parse_hex_color(s: &str) -> Option<Rgba> {
    let digits = s.strip_prefix('#').filter(|d| d.len() == 6)?;
    u32::from_str_radix(digits, 16).ok().map(crate::theme::hex)
}

/// Whether a background is dark (relative luminance below the midpoint).
pub fn is_dark(c: Rgba) -> bool {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.5
}

/// Lite's colours now, for `init`.
pub fn theme() -> proto::Theme {
    let bg = crate::theme::bg_primary();
    proto::Theme {
        background: hex_color(bg),
        foreground: hex_color(crate::theme::TEXT_PRIMARY),
        muted: hex_color(crate::theme::TEXT_MUTED),
        accent: hex_color(crate::theme::ACCENT),
        border: hex_color(crate::theme::border()),
        dark: is_dark(bg),
    }
}

/// A plugin frame (validated by the session: BGRA, `w*h*4` bytes) as gpui's image, with no conversion and no copy:
/// `RgbaImage` is only the container, the bytes stay in the BGRA order gpui's atlas takes.
pub fn render_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<RenderImage> {
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// A frame shown by [`render_image`] as a PNG, at its own resolution.
pub fn image_png(image: &RenderImage) -> Option<Vec<u8>> {
    let size = image.size(0);
    bgra_to_png(size.width.0 as u32, size.height.0 as u32, image.as_bytes(0)?)
}

/// A BGRA frame (straight alpha, tightly packed) as a PNG. None when the buffer doesn't match the size.
pub fn bgra_to_png(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || bgra.len() != sg_plugin::proto::frame_len(width, height)? {
        return None;
    }
    let mut rgba = bgra.to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgba).ok()?;
    writer.finish().ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, CursorStyle, Modifiers, MouseButton, NavigationDirection, ScrollDelta, point, px, size};
    use sg_plugin::proto;

    use super::{bgra_to_png, button, cursor, fit_contain, hex_color, image_png, is_dark, key_name, local, modifiers, parse_hex_color, render_image, scroll, typed_text};
    use crate::theme::hex;

    #[test]
    fn modifiers_and_buttons_map() {
        let m = Modifiers { shift: true, platform: true, ..Default::default() };
        assert_eq!(modifiers(&m), proto::Modifiers { shift: true, cmd: true, ctrl: false, alt: false });
        let m = Modifiers { control: true, alt: true, ..Default::default() };
        assert_eq!(modifiers(&m), proto::Modifiers { ctrl: true, alt: true, shift: false, cmd: false });
        assert_eq!(button(MouseButton::Left), proto::MouseButton::Left);
        assert_eq!(button(MouseButton::Right), proto::MouseButton::Right);
        assert_eq!(button(MouseButton::Middle), proto::MouseButton::Middle);
        assert_eq!(button(MouseButton::Navigate(NavigationDirection::Back)), proto::MouseButton::None);
    }

    #[test]
    fn positions_are_relative_to_the_body() {
        assert_eq!(local(point(px(110.), px(65.)), point(px(100.), px(40.))), (10., 25.));
        // A drag past the body's top-left keeps going, negative.
        assert_eq!(local(point(px(90.), px(30.)), point(px(100.), px(40.))), (-10., -10.));
    }

    #[test]
    fn wheel_towards_the_user_is_positive_dy() {
        // gpui: content moves up (negative y) when the wheel turns towards the user.
        assert_eq!(scroll(&ScrollDelta::Pixels(point(px(0.), px(-12.)))), (0., 12.));
        assert_eq!(scroll(&ScrollDelta::Pixels(point(px(5.), px(3.)))), (-5., -3.));
        assert_eq!(scroll(&ScrollDelta::Lines(point(0., -2.))), (0., 32.), "lines are 16 logical px");
    }

    #[test]
    fn key_names_and_text() {
        for (gpui, ours) in [("a", "a"), ("enter", "enter"), ("escape", "escape"), ("pageup", "pageup"), ("F5", "f5"), ("left", "left")] {
            assert_eq!(key_name(gpui), ours);
        }
        let none = Modifiers::default();
        assert_eq!(typed_text(Some("A"), &Modifiers { shift: true, ..none }).as_deref(), Some("A"));
        assert_eq!(typed_text(Some("ß"), &Modifiers { alt: true, ..none }).as_deref(), Some("ß"));
        assert_eq!(typed_text(Some("s"), &Modifiers { platform: true, ..none }), None, "⌘S types nothing");
        assert_eq!(typed_text(Some("c"), &Modifiers { control: true, ..none }), None);
        assert_eq!(typed_text(Some("\r"), &none), None, "Enter is a key, not text");
        assert_eq!(typed_text(None, &none), None);
    }

    #[test]
    fn cursors_map() {
        assert_eq!(cursor(proto::CursorStyle::Default), CursorStyle::Arrow);
        assert_eq!(cursor(proto::CursorStyle::Pointer), CursorStyle::PointingHand);
        assert_eq!(cursor(proto::CursorStyle::Grab), CursorStyle::OpenHand);
        assert_eq!(cursor(proto::CursorStyle::Grabbing), CursorStyle::ClosedHand);
        assert_eq!(cursor(proto::CursorStyle::Crosshair), CursorStyle::Crosshair);
        assert_eq!(cursor(proto::CursorStyle::Text), CursorStyle::IBeam);
    }

    #[test]
    fn frames_fit_inside_keeping_their_shape() {
        let area = Bounds { origin: point(px(10.), px(20.)), size: size(px(400.), px(300.)) };
        // Same shape at twice the resolution (a Retina frame): fills the area exactly.
        assert_eq!(fit_contain(800, 600, area), area);
        // Wider: full width, centred vertically.
        let b = fit_contain(800, 200, area);
        assert_eq!((b.size.width, b.size.height), (px(400.), px(100.)));
        assert_eq!((b.origin.x, b.origin.y), (px(10.), px(120.)));
        // Taller: full height, centred horizontally.
        let b = fit_contain(100, 300, area);
        assert_eq!((b.size.width, b.size.height), (px(100.), px(300.)));
        assert_eq!(b.origin.x, px(160.));
        // Degenerate.
        assert_eq!(fit_contain(0, 10, area).size, size(px(0.), px(0.)));
    }

    #[test]
    fn theme_colours() {
        assert_eq!(hex_color(hex(0x228df2)), "#228df2");
        assert_eq!(hex_color(hex(0x000000)), "#000000");
        assert!(is_dark(hex(0x1e1e1e)));
        assert!(!is_dark(hex(0xf0f0f0)));
        assert_eq!(parse_hex_color("#e0a040"), Some(hex(0xe0a040)));
        assert_eq!(parse_hex_color("e0a040"), None);
        assert_eq!(parse_hex_color("#zzzzzz"), None);
    }

    #[test]
    fn png_of_a_bgra_frame_round_trips() {
        // 2×1: a blue pixel, then a half-transparent red one (BGRA bytes).
        let bgra = [255, 0, 0, 255, 0, 0, 255, 128];
        let bytes = bgra_to_png(2, 1, &bgra).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height, info.color_type), (2, 1, png::ColorType::Rgba));
        assert_eq!(&buf[..8], &[0, 0, 255, 255, 255, 0, 0, 128]);
        assert!(bgra_to_png(2, 2, &bgra).is_none(), "wrong length");
        // Through gpui's image, as a pane holds it: the same bytes come back out.
        let shown = render_image(2, 1, bgra.to_vec()).unwrap();
        assert_eq!(shown.as_bytes(0).unwrap(), &bgra, "no conversion on the way in");
        assert_eq!(image_png(&shown).unwrap(), bgra_to_png(2, 1, &bgra).unwrap());
        assert!(render_image(2, 2, bgra.to_vec()).is_none(), "wrong length");
        assert!(bgra_to_png(0, 1, &[]).is_none());
    }
}
