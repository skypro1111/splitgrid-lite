//! Latency on a ~50 MB document with a 100k-char line: typing, moving, undo and the view's per-frame queries
//! must stay well under a few milliseconds each. Ignored by default; run in release:
//!
//! `cargo test -p sg-editor --release --test perf -- --ignored --nocapture`

use std::time::{Duration, Instant};

use sg_editor::find::{self, CancelToken, Query, Searcher};
use sg_editor::{Command, DisplayMap, Editor, LineLayout, Movement, PlainLayout, Selection, Selections, Settings};

const BUDGET: Duration = Duration::from_millis(4);

fn big_text() -> String {
    let line = "    let value_with_a_longish_name = compute(alpha, beta, 42); // comment\n";
    let mut text = String::with_capacity(51 << 20);
    text.push_str("fn main() {\n");
    while text.len() < 25 << 20 {
        text.push_str(line);
    }
    text.push_str(&"x".repeat(100_000));
    text.push('\n');
    while text.len() < 50 << 20 {
        text.push_str(line);
    }
    text.push_str("}\n");
    text
}

/// Runs `f` `n` times; returns the slowest run and the mean.
fn measure(name: &str, n: usize, mut f: impl FnMut(usize)) -> Duration {
    let mut worst = Duration::ZERO;
    let start = Instant::now();
    for i in 0..n {
        let t = Instant::now();
        f(i);
        worst = worst.max(t.elapsed());
    }
    let mean = start.elapsed() / n as u32;
    eprintln!("{name:<40} mean {:>9.1?}  worst {:>9.1?}", mean, worst);
    assert!(worst < BUDGET, "{name}: worst {worst:?} over the {BUDGET:?} budget");
    worst
}

#[test]
#[ignore = "perf: run in release with --ignored"]
fn fifty_megabytes_stay_interactive() {
    let t = Instant::now();
    let text = big_text();
    let mut e = Editor::new(&text, Settings::for_language("rust"));
    drop(text);
    eprintln!("load {:.1} MB: {:?}, {} lines", e.buffer().len() as f64 / 1048576.0, t.elapsed(), e.buffer().line_count());
    let layout = PlainLayout { tab_size: 4 };
    let mid_line = e.buffer().line_count() / 4;
    let long_line = (0..e.buffer().line_count()).find(|&l| e.buffer().line_len(l) == 100_000).expect("the long line");
    let mid = e.buffer().line_start(mid_line) + 10;
    e.set_selections(Selections::caret(mid));

    measure("type a char (middle)", 300, |i| {
        e.insert_text(if i % 7 == 0 { " " } else { "a" });
    });
    measure("undo", 50, |_| {
        e.handle(Command::Undo, &layout);
    });
    measure("redo", 50, |_| {
        e.handle(Command::Redo, &layout);
    });
    measure("backspace", 100, |_| {
        e.handle(Command::Backspace, &layout);
    });
    measure("newline with indent", 50, |_| {
        e.handle(Command::Newline, &layout);
    });
    let moves = [
        Movement::Left,
        Movement::Right,
        Movement::WordLeft,
        Movement::WordRight,
        Movement::Up,
        Movement::Down,
        Movement::LineStart,
        Movement::LineEnd,
        Movement::PageDown(60),
        Movement::PageUp(60),
    ];
    measure("move (mixed)", 1000, |i| {
        e.handle(Command::Move { movement: moves[i % moves.len()], select: i % 3 == 0 }, &layout);
    });
    measure("doc start / end", 20, |i| {
        let movement = if i % 2 == 0 { Movement::DocEnd } else { Movement::DocStart };
        e.handle(Command::Move { movement, select: false }, &layout);
    });

    // The 100k-char line: columns are O(line), still fine.
    let on_long = e.buffer().line_start(long_line) + 50_000;
    e.set_selections(Selections::caret(on_long));
    measure("type on the 100k-char line", 100, |_| {
        e.insert_text("y");
    });
    measure("up/down onto the 100k-char line", 100, |i| {
        let movement = if i % 2 == 0 { Movement::Down } else { Movement::Up };
        e.handle(Command::Move { movement, select: false }, &layout);
    });
    e.set_selections(Selections::caret(on_long));
    measure("word moves in the 100k-char line", 100, |i| {
        let movement = if i % 2 == 0 { Movement::WordRight } else { Movement::WordLeft };
        e.handle(Command::Move { movement, select: false }, &layout);
    });

    // Multi-cursor typing: 100 carets.
    let carets: Vec<Selection> = (0..100).map(|k| Selection::caret(e.buffer().line_start(mid_line + k * 3) + 4)).collect();
    e.set_selections(Selections::new(carets, 0));
    measure("type at 100 cursors", 100, |_| {
        e.insert_text("z");
    });
    measure("move lines down at 100 cursors", 20, |_| {
        e.handle(Command::MoveLinesDown, &layout);
    });
    measure("toggle comment at 100 cursors", 20, |_| {
        e.handle(Command::ToggleLineComment, &layout);
    });

    // The view's per-frame work, wrap off.
    let mut map = DisplayMap::new(e.buffer(), 4);
    map.set_folds(e.folds());
    let rows = map.row_count();
    measure("display rows for one screen (60)", 200, |i| {
        let start = (i * 7919) % rows;
        let r = map.rows(e.buffer(), start..start + 60);
        assert!(!r.is_empty());
    });
    measure("line <-> row, row_col, offset_at", 2000, |i| {
        let line = (i * 104_729) % e.buffer().line_count();
        let row = map.line_to_row(line);
        let _ = map.row_to_line(row);
        let o = e.buffer().line_start(line);
        let (r, c) = map.row_col(e.buffer(), o);
        let _ = map.offset_at(e.buffer(), r, c);
    });
    e.set_selections(Selections::caret(mid));
    measure("type + display map update", 200, |_| {
        let out = e.insert_text("q");
        map.apply_edits(e.buffer(), &out.edits);
    });
    let s = Searcher::new(&Query::literal("compute")).unwrap();
    measure("find in the visible range", 200, |i| {
        let line = (i * 7919) % e.buffer().line_count();
        let a = e.buffer().line_start(line);
        let b = e.buffer().line_start((line + 60).min(e.buffer().max_line()));
        let _ = find::find_in_range(e.rope(), &s, a..b);
    });
    measure("bracket match at the caret", 200, |i| {
        let line = (i * 7919) % e.buffer().line_count();
        let o = e.buffer().line_start(line) + 40;
        let _ = sg_editor::matching_bracket(e.buffer(), o);
    });

    // Many folds: typing on visible lines is O(log folds), adding lines O(folds).
    let mut small = String::new();
    while small.len() < 2 << 20 {
        small.push_str("fn item() {\n    let a = 1;\n    call(a);\n}\n");
    }
    let mut f = Editor::new(&small, Settings::for_language("rust"));
    let ranges = sg_editor::compute_fold_ranges(f.rope(), f.version(), 4, false, &CancelToken::new()).unwrap();
    f.set_fold_ranges(ranges);
    f.handle(Command::FoldAll, &layout);
    eprintln!("{:<40} {}", "folds in the 2 MB file", f.folds().folded().count());
    let headers: Vec<Selection> = (0..100).map(|k| Selection::caret(f.buffer().line_end(k * 4 * 40))).collect();
    f.set_selections(Selections::new(headers.clone(), 0));
    measure("type at 100 cursors, 5000 folds", 50, |_| {
        f.insert_text("x");
    });
    measure("newline at 100 cursors, 5000 folds", 10, |_| {
        f.set_selections(Selections::new(headers.clone(), 0));
        f.handle(Command::Undo, &layout);
        f.handle(Command::Newline, &layout);
    });

    // Wrap on, at the 2 MB limit.
    let mut w = Editor::new(&small, Settings::for_language("rust"));
    let t = Instant::now();
    let mut wmap = DisplayMap::new(w.buffer(), 4);
    wmap.set_wrap(w.buffer(), Some(20), 4);
    eprintln!("{:<40} {:>9.1?}  ({} rows)", "wrap 2 MB at 20 columns", t.elapsed(), wmap.row_count());
    w.set_selections(Selections::caret(w.buffer().line_start(30_000) + 10));
    measure("type + wrapped display map update", 100, |i| {
        let out = if i % 10 == 9 { w.handle(Command::Newline, &layout) } else { w.insert_text("word ") };
        wmap.apply_edits(w.buffer(), &out.edits);
        wmap.set_folds(w.folds());
    });

    // Whole-document operations are explicit and bounded; report them without the per-keystroke budget.
    let t = Instant::now();
    let n = find::count(e.rope(), &s, find::MATCH_CAP, &CancelToken::new()).unwrap();
    eprintln!("{:<40} {:>9.1?}  ({n})", "count matches (capped)", t.elapsed());
    let t = Instant::now();
    let none = Searcher::new(&Query::literal("no such text anywhere")).unwrap();
    assert!(find::find_next(e.rope(), &none, 0, &CancelToken::new()).is_none());
    eprintln!("{:<40} {:>9.1?}", "find next, no match (full scan)", t.elapsed());
    let t = Instant::now();
    let ranges = sg_editor::indent_ranges(e.rope(), 4, false, &CancelToken::new()).unwrap();
    eprintln!("{:<40} {:>9.1?}  ({} ranges)", "indent folding ranges", t.elapsed(), ranges.len());
    let t = Instant::now();
    let _ = sg_editor::detect_indentation(e.rope());
    eprintln!("{:<40} {:>9.1?}", "detect indentation", t.elapsed());
    let t = Instant::now();
    let out = e.replace_all(&s, "evaluate", &CancelToken::new()).unwrap();
    eprintln!("{:<40} {:>9.1?}  ({} edits)", "replace all (50 MB)", t.elapsed(), out.edits.len());
    let t = Instant::now();
    e.handle(Command::Undo, &layout);
    eprintln!("{:<40} {:>9.1?}", "undo replace all", t.elapsed());
    let _ = layout.row_count(e.buffer());
}
