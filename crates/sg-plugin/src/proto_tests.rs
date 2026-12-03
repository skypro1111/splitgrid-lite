use super::*;
use serde_json::json;

fn raw(json: &[u8], blob: &[u8]) -> Vec<u8> {
    let mut out = (json.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    out.extend_from_slice(json);
    out.extend_from_slice(blob);
    out
}

#[test]
fn round_trip_host_messages() {
    let msgs = vec![
        HostMsg::Init(Init { pane: "c1".into(), state: json!({"color": "#ff0000"}), scale: 2.0, ..Init::default() }),
        HostMsg::Resize { size: Size::new(300.5, 200.0), scale: 2.0 },
        HostMsg::Mouse(Mouse { kind: MouseKind::Down, x: 1.5, y: 2.0, button: MouseButton::Left, clicks: 2, ..Mouse::default() }),
        HostMsg::Key(Key { kind: KeyKind::Down, key: "a".into(), text: Some("A".into()), repeat: true, ..Key::default() }),
        HostMsg::Focus { focused: true },
        HostMsg::Command(Command { id: 7, argv: vec!["view".into(), "front".into()], cwd: Some("/tmp".into()), source: Source::Agent }),
        HostMsg::Shutdown {},
    ];
    let mut wire = Vec::new();
    for m in &msgs {
        write_message(&mut wire, m, &[]).unwrap();
    }
    let mut r = &wire[..];
    for m in &msgs {
        let got = read_message(&mut r).unwrap().unwrap();
        assert!(got.blob.is_empty());
        assert_eq!(&got.decode::<HostMsg>().unwrap(), m);
    }
    assert_eq!(read_message(&mut r).unwrap(), None);
}

#[test]
fn round_trip_frame_with_blob() {
    let pixels: Vec<u8> = (0..frame_len(3, 2).unwrap()).map(|i| i as u8).collect();
    let mut wire = Vec::new();
    write_message(&mut wire, &PluginMsg::Frame { width: 3, height: 2, format: FrameFormat::Bgra8 }, &pixels).unwrap();
    write_message(&mut wire, &PluginMsg::Reply { id: 1, body: json!({"ok": true}) }, &[]).unwrap();
    let mut r = &wire[..];
    let m = read_message(&mut r).unwrap().unwrap();
    assert_eq!(m.decode::<PluginMsg>().unwrap(), PluginMsg::Frame { width: 3, height: 2, format: FrameFormat::Bgra8 });
    assert_eq!(m.blob, pixels);
    let m = read_message(&mut r).unwrap().unwrap();
    assert_eq!(m.decode::<PluginMsg>().unwrap(), PluginMsg::Reply { id: 1, body: json!({"ok": true}) });
}

#[test]
fn wire_layout_is_as_documented() {
    let mut wire = Vec::new();
    write_message(&mut wire, &PluginMsg::Title { text: "x".into() }, &[9, 9]).unwrap();
    let json = br#"{"type":"title","text":"x"}"#;
    assert_eq!(wire, raw(json, &[9, 9]));
}

#[test]
fn truncated_input_is_unexpected_eof() {
    let mut wire = Vec::new();
    write_message(&mut wire, &PluginMsg::Frame { width: 1, height: 1, format: FrameFormat::Bgra8 }, &[1, 2, 3, 4]).unwrap();
    for cut in 1..wire.len() {
        let err = read_message(&mut &wire[..cut]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof, "cut at {cut}");
    }
    assert_eq!(read_message(&mut &wire[..0]).unwrap(), None);
}

#[test]
fn oversized_lengths_are_rejected_without_reading() {
    let mut head = (MAX_JSON_LEN + 1).to_le_bytes().to_vec();
    head.extend_from_slice(&0u32.to_le_bytes());
    let err = read_message(&mut &head[..]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    let mut head = 2u32.to_le_bytes().to_vec();
    head.extend_from_slice(&u32::MAX.to_le_bytes());
    head.extend_from_slice(b"{}");
    let err = read_message(&mut &head[..]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // A header within the limits but on a short stream: no up-front allocation of the claimed size, just EOF.
    let mut head = 2u32.to_le_bytes().to_vec();
    head.extend_from_slice(&MAX_BLOB_LEN.to_le_bytes());
    head.extend_from_slice(b"{}abc");
    assert_eq!(read_message(&mut &head[..]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
}

#[test]
fn encode_rejects_oversized_blob() {
    let err = encode_head(&PluginMsg::Unknown, MAX_BLOB_LEN as usize + 1).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn unknown_types_and_fields_are_tolerated() {
    let wire = [
        raw(br#"{"type":"hologram","depth":3}"#, b"zz"),
        raw(br#"{"type":"title","text":"t","emoji":"x","nested":{"a":1}}"#, &[]),
        raw(br#"{"type":"cursor","style":"zoom-in"}"#, &[]),
        raw(br#"{"type":"log","level":"fatal","message":"m"}"#, &[]),
        raw(br#"{"type":"frame","width":1,"height":1,"format":"rgba16f"}"#, &[0; 8]),
    ]
    .concat();
    let mut r = &wire[..];
    let mut next = || read_message(&mut r).unwrap().unwrap().decode::<PluginMsg>().unwrap();
    assert_eq!(next(), PluginMsg::Unknown);
    assert_eq!(next(), PluginMsg::Title { text: "t".into() });
    assert_eq!(next(), PluginMsg::Cursor { style: CursorStyle::Default });
    assert_eq!(next(), PluginMsg::Log { level: LogLevel::Info, message: "m".into() });
    assert_eq!(next(), PluginMsg::Frame { width: 1, height: 1, format: FrameFormat::Unknown });

    let host: HostMsg = serde_json::from_str(r#"{"type":"teleport","to":"mars"}"#).unwrap();
    assert_eq!(host, HostMsg::Unknown);
    let host: HostMsg = serde_json::from_str(r#"{"type":"mouse","kind":"pinch","x":1,"y":2,"button":"back","pressure":0.5}"#).unwrap();
    assert_eq!(host, HostMsg::Mouse(Mouse { kind: MouseKind::Unknown, x: 1.0, y: 2.0, button: MouseButton::None, ..Mouse::default() }));
    let host: HostMsg = serde_json::from_str(r#"{"type":"command","id":3,"argv":["a"],"source":"cron"}"#).unwrap();
    assert_eq!(host, HostMsg::Command(Command { id: 3, argv: vec!["a".into()], cwd: None, source: Source::Unknown }));
    let host: HostMsg = serde_json::from_str(r#"{"type":"shutdown","reason":"quit"}"#).unwrap();
    assert_eq!(host, HostMsg::Shutdown {});
}

#[test]
fn init_minimal_fields_take_defaults() {
    let host: HostMsg =
        serde_json::from_str(r#"{"type":"init","protocol":1,"pane":"p","size":{"w":10,"h":20},"scale":1,"data_dir":"/d"}"#).unwrap();
    let HostMsg::Init(init) = host else { panic!() };
    assert_eq!(init.state, Value::Null);
    assert_eq!(init.theme, Theme::default());
    assert_eq!(init.size, Size::new(10.0, 20.0));
}

#[test]
fn bad_body_of_known_type_is_a_decode_error_not_a_framing_error() {
    let wire = [raw(br#"{"type":"title","text":42}"#, &[]), raw(br#"{"type":"title","text":"ok"}"#, &[])].concat();
    let mut r = &wire[..];
    assert!(read_message(&mut r).unwrap().unwrap().decode::<PluginMsg>().is_err());
    assert_eq!(read_message(&mut r).unwrap().unwrap().decode::<PluginMsg>().unwrap(), PluginMsg::Title { text: "ok".into() });
}

#[test]
fn frame_len_limits() {
    assert_eq!(frame_len(2, 3), Some(24));
    assert_eq!(frame_len(0, 3), None);
    assert_eq!(frame_len(3, 0), None);
    assert_eq!(frame_len(MAX_FRAME_SIDE + 1, 1), None);
    assert_eq!(frame_len(MAX_FRAME_SIDE, MAX_FRAME_SIDE), Some(MAX_BLOB_LEN as usize));
}

#[test]
fn device_pixels_rounds_and_clamps() {
    assert_eq!(Size::new(100.4, 50.0).device_pixels(2.0), (201, 100));
    assert_eq!(Size::new(0.0, -5.0).device_pixels(2.0), (1, 1));
    assert_eq!(Size::new(1e9, 10.0).device_pixels(1.0), (MAX_FRAME_SIDE, 10));
}

#[test]
fn coalesce_keeps_latest_move_and_resize_only() {
    let mv = |x: f32| HostMsg::Mouse(Mouse { kind: MouseKind::Move, x, ..Mouse::default() });
    let down = HostMsg::Mouse(Mouse { kind: MouseKind::Down, button: MouseButton::Left, ..Mouse::default() });
    let rs = |w: f32| HostMsg::Resize { size: Size::new(w, 1.0), scale: 1.0 };
    let out = coalesce(vec![mv(1.0), mv(2.0), down.clone(), mv(3.0), mv(4.0), rs(1.0), rs(2.0), HostMsg::Focus { focused: true }, rs(3.0)]);
    assert_eq!(out, vec![mv(2.0), down, mv(4.0), rs(2.0), HostMsg::Focus { focused: true }, rs(3.0)]);
}

#[test]
fn error_reply_shape() {
    assert_eq!(error_reply("timeout", "slow"), json!({"ok": false, "error": "timeout", "message": "slow"}));
}
