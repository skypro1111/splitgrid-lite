//! A tiny plugin on the SDK, for tests and as a host fixture.
//!
//! Draws a test pattern at the pane's device-pixel size: the top half solid in the current colour (so pixel (0, 0)
//! is always that colour), the bottom half a grey ramp with a 32-pixel grid, a border that brightens with focus,
//! and a white cross at the last mouse position.
//!
//! Commands: `ping`, `echo <args…>`, `color [#rrggbb]` (no argument: report it; persisted through `state` and
//! restored from `init.state`), `title <text…>`, `size`, `sleep <ms>`, `crash` (exits with status 3), `print` (a
//! stray `println!`, then a normal reply).

use std::io::Write;
use std::time::Duration;

use serde_json::{Value, json};
use sg_plugin::proto::{Command, CursorStyle, Init, LogLevel, Mouse, MouseKind, Size, error_reply};
use sg_plugin::sdk::{self, Host, Plugin};

const DEFAULT_COLOR: [u8; 3] = [0x3a, 0x7b, 0xd5];

struct Demo {
    host: Option<Host>,
    size: Size,
    scale: f32,
    color: [u8; 3],
    mouse: Option<(f32, f32)>,
    focused: bool,
}

fn parse_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

impl Demo {
    fn draw(&self) {
        let Some(host) = &self.host else { return };
        let (w, h) = self.size.device_pixels(self.scale);
        let mut px = vec![0u8; (w * h * 4) as usize];
        let [r, g, b] = self.color;
        let border = if self.focused { 0xe0 } else { 0x60 };
        let cross = self.mouse.map(|(x, y)| ((x * self.scale) as i64, (y * self.scale) as i64));
        let arm = (8.0 * self.scale) as i64;
        for y in 0..h {
            for x in 0..w {
                let (xi, yi) = (x as i64, y as i64);
                let on_cross = cross.is_some_and(|(cx, cy)| (xi == cx && (yi - cy).abs() <= arm) || (yi == cy && (xi - cx).abs() <= arm));
                let on_border = (x == 0 && y > 0) || y == h - 1 || x == w - 1;
                let bgra = if on_cross {
                    [0xff, 0xff, 0xff, 0xff]
                } else if on_border {
                    [border, border, border, 0xff]
                } else if y < h / 2 || h == 1 {
                    [b, g, r, 0xff]
                } else {
                    let v = if x % 32 == 0 || y % 32 == 0 { 0x20 } else { (x * 255 / w.max(1)) as u8 };
                    [v, v, v, 0xff]
                };
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&bgra);
            }
        }
        host.frame(w, h, &px);
    }
}

impl Plugin for Demo {
    fn init(&mut self, init: Init, host: Host) {
        if let Some(c) = init.state.get("color").and_then(Value::as_str).and_then(parse_color) {
            self.color = c;
        }
        self.size = init.size;
        self.scale = init.scale;
        host.title("Demo");
        host.cursor(CursorStyle::Crosshair);
        host.log(LogLevel::Info, format!("demo started for pane {}", init.pane));
        self.host = Some(host);
        self.draw();
    }

    fn resize(&mut self, size: Size, scale: f32) {
        self.size = size;
        self.scale = scale;
        self.draw();
    }

    fn mouse(&mut self, ev: Mouse) {
        self.mouse = match ev.kind {
            MouseKind::Leave => None,
            _ => Some((ev.x, ev.y)),
        };
        self.draw();
    }

    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        self.draw();
    }

    fn command(&mut self, cmd: Command) -> Value {
        let args = cmd.argv.get(1..).unwrap_or_default();
        match cmd.argv.first().map(String::as_str) {
            Some("ping") => json!({"ok": true, "pong": true}),
            Some("echo") => json!({"ok": true, "args": args}),
            Some("color") => match args.first() {
                None => json!({"ok": true, "color": hex(self.color)}),
                Some(s) => match parse_color(s) {
                    Some(c) => {
                        self.color = c;
                        if let Some(host) = &self.host {
                            host.state(json!({"color": hex(c)}));
                        }
                        self.draw();
                        json!({"ok": true, "color": hex(c)})
                    }
                    None => error_reply("bad_color", format!("{s:?} is not #rrggbb")),
                },
            },
            Some("title") => {
                let text = args.join(" ");
                if let Some(host) = &self.host {
                    host.title(text.clone());
                }
                json!({"ok": true, "title": text})
            }
            Some("size") => {
                let (w, h) = self.size.device_pixels(self.scale);
                json!({"ok": true, "w": self.size.w, "h": self.size.h, "scale": self.scale, "pixels": [w, h]})
            }
            Some("sleep") => match args.first().and_then(|s| s.parse::<u64>().ok()) {
                Some(ms) => {
                    std::thread::sleep(Duration::from_millis(ms));
                    json!({"ok": true, "slept": ms})
                }
                None => error_reply("usage", "sleep <ms>"),
            },
            Some("crash") => {
                eprintln!("demo: crashing on request");
                std::process::exit(3);
            }
            Some("print") => {
                println!("demo: this stray line must not reach the protocol stream");
                print!("demo: nor this one without a newline");
                let _ = std::io::stdout().flush();
                json!({"ok": true, "printed": true})
            }
            Some(other) => error_reply("unknown_command", format!("unknown command {other:?}")),
            None => error_reply("unknown_command", "empty command"),
        }
    }
}

fn main() {
    let demo = Demo { host: None, size: Size::default(), scale: 1.0, color: DEFAULT_COLOR, mouse: None, focused: false };
    if let Err(e) = sdk::run(demo) {
        eprintln!("sg-plugin-demo: {e}");
        std::process::exit(2);
    }
}
