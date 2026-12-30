use std::collections::HashSet;

use gpui_whiteboard::{ElementKind, Font, Scene, SegmentStyle};
use serde_json::{Map, Value as Json, json};

use super::{Flow, add, bounds, clear, color_text, delete, describe_some, facing, fit, layout, parse_color, resync_anchors, specs_from, update};

fn specs(v: Json) -> Vec<Map<String, Json>> {
    specs_from(&v.to_string()).unwrap()
}

fn no_import(_: &str) -> Result<(String, f32, f32), String> {
    Err("no images here".into())
}

fn add_ok(scene: &mut Scene, v: Json) -> super::Added {
    add(scene, &specs(v), &Font::default(), &mut no_import).unwrap()
}

fn seg(scene: &Scene, id: u64) -> gpui_whiteboard::SegGeom {
    match &scene.elements.iter().find(|e| e.id == id).unwrap().kind {
        ElementKind::Arrow(s) | ElementKind::Line(s) => *s,
        k => panic!("not a segment: {k:?}"),
    }
}

#[test]
fn colours_parse_and_print() {
    assert_eq!(parse_color("#ff0000").unwrap(), 0xff0000ff);
    assert_eq!(parse_color("f00").unwrap(), 0xff0000ff);
    assert_eq!(parse_color("#11223344").unwrap(), 0x11223344);
    assert_eq!(parse_color(" Blue ").unwrap(), 0x3e8ef7ff);
    assert!(parse_color("#12345").is_err() && parse_color("nope").is_err() && parse_color("#gg0000").is_err());
    assert_eq!(color_text(0xff0000ff), "#ff0000");
    assert_eq!(color_text(0x11223344), "#11223344");
}

#[test]
fn a_batch_is_an_object_an_array_or_elements() {
    assert_eq!(specs_from(r#"{"kind":"rect"}"#).unwrap().len(), 1);
    assert_eq!(specs_from(r#"[{"kind":"rect"},{"kind":"ellipse"}]"#).unwrap().len(), 2);
    assert_eq!(specs_from(r#"{"elements":[{"kind":"rect"}]}"#).unwrap().len(), 1);
    assert!(specs_from("[]").is_err());
    assert!(specs_from("[1]").is_err());
    assert!(specs_from("{nope").unwrap_err().starts_with("not JSON"));
    let big = Json::Array(vec![json!({"kind":"rect"}); super::MAX_BATCH + 1]).to_string();
    assert!(specs_from(&big).is_err());
}

#[test]
fn a_diagram_in_one_batch_binds_arrows_by_ref() {
    let mut scene = Scene::default();
    let added = add_ok(
        &mut scene,
        json!([
            {"kind": "rect", "ref": "api", "x": 0, "y": 0, "text": "API", "fill": "#ddeeff"},
            {"kind": "diamond", "ref": "db", "x": 0, "y": 300, "w": 120, "h": 120, "text": "DB?"},
            {"kind": "arrow", "from": "api", "to": "db", "dashed": true, "color": "red"},
        ]),
    );
    assert_eq!(added.ids, vec![0, 1, 2]);
    assert_eq!(added.refs, json!({"api": 0, "db": 1}).as_object().unwrap().clone());
    let a = seg(&scene, 2);
    assert_eq!((a.start_anchor.unwrap().element_id, a.end_anchor.unwrap().element_id), (0, 1));
    // The API box's bottom middle to the diamond's top middle.
    assert_eq!((a.x1, a.y1, a.x2, a.y2), (80., 80., 60., 300.));
    assert_eq!(a.style, SegmentStyle::Dashed);
    assert_eq!(scene.elements[2].stroke, Some(0xe5484dff));
    assert_eq!(scene.elements[0].label.as_deref(), Some("API"));
    assert_eq!(scene.elements[0].fill, Some(0xddeeffff));
}

#[test]
fn a_bad_item_leaves_the_board_as_it_was() {
    let mut scene = Scene::default();
    add_ok(&mut scene, json!({"kind": "rect", "x": 0, "y": 0}));
    let before = scene.to_json();
    for bad in [
        json!([{"kind": "rect"}, {"kind": "blob"}]),
        json!([{"kind": "arrow", "from": "nowhere", "to": 0}]),
        json!([{"kind": "rect", "color": "plaid"}]),
        json!([{"kind": "text"}]),
        json!([{"kind": "rect", "ref": "a"}, {"kind": "rect", "ref": "a"}]),
        json!([{"kind": "image", "path": "/x.png"}]),
    ] {
        let err = add(&mut scene, &specs(bad.clone()), &Font::default(), &mut no_import).unwrap_err();
        assert!(err.starts_with("item "), "{bad}: {err}");
        assert_eq!(scene.to_json(), before, "{bad} changed the board");
    }
}

#[test]
fn unplaced_shapes_go_in_a_row_under_the_board() {
    let mut scene = Scene::default();
    add_ok(&mut scene, json!({"kind": "rect", "x": 10, "y": 20, "h": 100}));
    let added = add_ok(&mut scene, json!([{"kind": "rect"}, {"kind": "sticky", "text": "todo"}]));
    let font = Font::default();
    let b1 = bounds(&scene.elements[added.ids[0] as usize], &font);
    let b2 = bounds(&scene.elements[added.ids[1] as usize], &font);
    assert_eq!(b1[..2], [10., 210.]);
    assert_eq!(b2[..2], [10. + super::BOX_W + 60., 210.]);
    assert!(matches!(scene.elements[2].kind, ElementKind::Sticky(_)) && scene.elements[2].fill.is_some());
}

#[test]
fn an_arrow_label_becomes_a_text_at_its_middle() {
    let mut scene = Scene::default();
    let added = add_ok(&mut scene, json!({"kind": "arrow", "x1": 0, "y1": 0, "x2": 200, "y2": 0, "text": "calls"}));
    assert_eq!(added.ids.len(), 2);
    match &scene.elements[1].kind {
        ElementKind::Text(t) => {
            assert_eq!(t.content, "calls");
            assert!(t.x < 100. && t.x > 0. && t.y < 0.);
        }
        k => panic!("{k:?}"),
    }
}

#[test]
fn moving_a_shape_takes_its_arrows_along() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(&mut scene, json!([{"kind": "rect", "ref": "a", "x": 0, "y": 0}, {"kind": "rect", "ref": "b", "x": 0, "y": 300}, {"kind": "arrow", "from": "a", "to": "b"}]));
    // b to the right of a: the arrow leaves a's right side for b's left.
    let ids = update(&mut scene, &specs(json!({"id": 1, "x": 500, "y": 0, "text": "moved", "fill": "none"})), &font).unwrap();
    assert_eq!(ids, vec![1]);
    let a = seg(&scene, 2);
    assert_eq!((a.start_anchor.unwrap().connector, a.end_anchor.unwrap().connector), (1, 3));
    assert_eq!((a.x1, a.y1, a.x2, a.y2), (160., 40., 500., 40.));
    assert_eq!(scene.elements[1].label.as_deref(), Some("moved"));
    // dx/dy moves relative; a missing id changes nothing.
    update(&mut scene, &specs(json!({"id": 0, "dx": 10})), &font).unwrap();
    assert_eq!(bounds(&scene.elements[0], &font)[0], 10.);
    let before = scene.to_json();
    assert!(update(&mut scene, &specs(json!([{"id": 0, "x": 99}, {"id": 42}])), &font).unwrap_err().contains("no element 42"));
    assert!(update(&mut scene, &specs(json!({"id": 2, "text": "x"})), &font).is_err(), "arrows carry no text");
    assert_eq!(scene.to_json(), before);
}

#[test]
fn rebinding_and_loosening_an_arrow() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(&mut scene, json!([{"kind": "rect", "x": 0, "y": 0}, {"kind": "rect", "x": 400, "y": 0}, {"kind": "ellipse", "x": 0, "y": 400}, {"kind": "arrow", "from": 0, "to": 1}]));
    update(&mut scene, &specs(json!({"id": 3, "to": 2})), &font).unwrap();
    assert_eq!(seg(&scene, 3).end_anchor.unwrap().element_id, 2);
    update(&mut scene, &specs(json!({"id": 3, "x2": 900, "y2": 900})), &font).unwrap();
    let s = seg(&scene, 3);
    assert!(s.end_anchor.is_none() && (s.x2, s.y2) == (900., 900.));
}

#[test]
fn deleting_a_shape_loosens_its_arrows() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(&mut scene, json!([{"kind": "rect", "ref": "a", "x": 0, "y": 0}, {"kind": "rect", "ref": "b", "x": 0, "y": 300}, {"kind": "arrow", "from": "a", "to": "b"}]));
    assert_eq!(delete(&mut scene, &[42, 1], &font), Err(vec![42]));
    assert_eq!(scene.elements.len(), 3);
    assert_eq!(delete(&mut scene, &[1], &font), Ok(1));
    let s = seg(&scene, 2);
    assert!(s.start_anchor.is_some() && s.end_anchor.is_none());
    assert_eq!(clear(&mut scene), 2);
    assert!(scene.elements.is_empty());
}

#[test]
fn layout_layers_a_flow_along_its_arrows() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(
        &mut scene,
        json!([
            {"kind": "rect", "ref": "c", "x": 700, "y": -50},
            {"kind": "rect", "ref": "a", "x": 100, "y": 100},
            {"kind": "rect", "ref": "b", "x": 400, "y": 400},
            {"kind": "rect", "ref": "lone", "x": 0, "y": 900},
            {"kind": "arrow", "from": "a", "to": "b"},
            {"kind": "arrow", "from": "b", "to": "c"},
        ]),
    );
    assert!(layout(&mut scene, Flow::Down, &font) > 0);
    let y = |id: usize| bounds(&scene.elements[id], &font)[1];
    let cx = |id: usize| {
        let b = bounds(&scene.elements[id], &font);
        b[0] + b[2] / 2.
    };
    assert!(y(1) < y(2) && y(2) < y(0) && y(0) < y(3), "a, b, c, then the loose one");
    assert_eq!((cx(1), cx(2)), (cx(2), cx(0)), "a single chain lines up");
    // The arrows run bottom to top now.
    let s = seg(&scene, 4);
    assert_eq!((s.start_anchor.unwrap().connector, s.end_anchor.unwrap().connector), (2, 0));
    // Keeps the old top-left.
    let b = super::scene_bounds(&scene, &font).unwrap();
    assert_eq!(b[..2], [0., -50.]);

    // Flowing right: x grows along the chain.
    layout(&mut scene, Flow::Right, &font);
    let x = |id: usize| bounds(&scene.elements[id], &font)[0];
    assert!(x(1) < x(2) && x(2) < x(0));
}

#[test]
fn layout_without_arrows_makes_a_grid() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(&mut scene, json!([{"kind": "rect", "x": 0, "y": 0}, {"kind": "rect", "x": 5, "y": 900}, {"kind": "rect", "x": 900, "y": 5}, {"kind": "rect", "x": 300, "y": 300}]));
    layout(&mut scene, Flow::Down, &font);
    let mut rows: Vec<f32> = scene.elements.iter().map(|e| bounds(e, &font)[1]).collect();
    rows.sort_by(f32::total_cmp);
    rows.dedup();
    assert_eq!(rows.len(), 2, "four shapes, two rows of two");
}

#[test]
fn fit_shows_everything_at_most_at_full_size() {
    let mut scene = Scene::default();
    let font = Font::default();
    assert_eq!(fit(&scene, &font, (800., 600.)).zoom, 1.);
    add_ok(&mut scene, json!([{"kind": "rect", "x": 0, "y": 0, "w": 4000, "h": 100}]));
    let cam = fit(&scene, &font, (800., 600.));
    assert!(cam.zoom < 0.2 && cam.zoom >= 0.1);
    // The content's centre is the viewport's centre.
    assert!((cam.x + 400. / cam.zoom - 2000.).abs() < 0.5 && (cam.y + 300. / cam.zoom - 50.).abs() < 0.5);
    clear(&mut scene);
    add_ok(&mut scene, json!({"kind": "rect", "x": 0, "y": 0, "w": 10, "h": 10}));
    assert_eq!(fit(&scene, &font, (800., 600.)).zoom, 1.);
}

#[test]
fn describe_lists_what_an_agent_needs() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(
        &mut scene,
        json!([{"kind": "round_rect", "x": 0, "y": 0, "text": "Svc", "color": "#123456"}, {"kind": "text", "x": 0, "y": 200, "text": "note", "size": 24}, {"kind": "arrow", "from": 0, "to": 1}]),
    );
    let all = describe_some(&scene, &font, &[]).unwrap();
    assert_eq!(all[0], json!({"id": 0, "kind": "round_rect", "x": 0.0, "y": 0.0, "w": 160.0, "h": 80.0, "text": "Svc", "color": "#123456"}));
    assert_eq!(all[1]["kind"], "text");
    assert_eq!(all[1]["text"], "note");
    assert_eq!(all[1]["size"], 24.0);
    assert_eq!((all[2]["from"].clone(), all[2]["to"].clone()), (json!(0), json!(1)));
    assert_eq!(describe_some(&scene, &font, &[1]).unwrap().len(), 1);
    assert_eq!(describe_some(&scene, &font, &[1, 9]), Err(vec![9]));
}

#[test]
fn images_come_through_the_import_hook() {
    let mut scene = Scene::default();
    let mut seen = Vec::new();
    let mut import = |p: &str| {
        seen.push(p.to_owned());
        Ok(("abc.png".to_owned(), 800., 400.))
    };
    add(&mut scene, &specs(json!({"kind": "image", "path": "/tmp/shot.png", "x": 0, "y": 0})), &Font::default(), &mut import).unwrap();
    assert_eq!(seen, ["/tmp/shot.png"]);
    match &scene.elements[0].kind {
        ElementKind::Image(im) => assert_eq!((im.src.as_str(), im.w, im.h), ("abc.png", 400., 200.)),
        k => panic!("{k:?}"),
    }
}

#[test]
fn what_agents_make_survives_the_crate_json() {
    let mut scene = Scene::default();
    let font = Font::default();
    add_ok(
        &mut scene,
        json!([
            {"kind": "rect", "ref": "a", "x": 0, "y": 0, "text": "A", "group": "g"},
            {"kind": "hexagon", "ref": "b", "x": 300, "y": 0, "group": "g"},
            {"kind": "arrow", "from": "a", "to": "b", "bend": 0.2},
            {"kind": "draw", "points": [[0, 0], [5, 5], [9, 2]], "color": "#00ff0080"},
            {"kind": "text", "x": 0, "y": 300, "text": "hi"},
        ]),
    );
    assert_eq!(scene.elements[0].group, scene.elements[1].group);
    assert!(scene.elements[0].group.is_some());
    let back = Scene::from_json(&scene.to_json());
    assert_eq!(describe_some(&back, &font, &[]).unwrap(), describe_some(&scene, &font, &[]).unwrap());
    assert_eq!(back.to_json(), scene.to_json());
}

#[test]
fn facing_sides() {
    let a = [0., 0., 10., 10.];
    assert_eq!(facing(a, [0., 100., 10., 10.]), (2, 0));
    assert_eq!(facing(a, [0., -100., 10., 10.]), (0, 2));
    assert_eq!(facing(a, [100., 0., 10., 10.]), (1, 3));
    assert_eq!(facing(a, [-100., 0., 10., 10.]), (3, 1));
    // resync with nothing bound is a no-op.
    let mut scene = Scene::default();
    resync_anchors(&mut scene, &Font::default(), true, &HashSet::new());
}
