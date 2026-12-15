use std::time::{Duration, Instant};

use super::*;
use crate::buffer::Point;
use crate::folding::FoldRange;
use crate::movement::PlainLayout;
use crate::test_util::{parse, render};

const L: PlainLayout = PlainLayout { tab_size: 4 };

fn editor(marked: &str) -> Editor {
    let (buf, sels) = parse(marked);
    let mut e = Editor::from_buffer(buf, Settings::for_language("rust"));
    e.set_selections(sels);
    e.set_now(Some(Instant::now()));
    e
}

fn show(e: &Editor) -> String {
    render(e.buffer(), e.selections())
}

fn run(e: &mut Editor, cmd: Command) -> Outcome {
    e.handle(cmd, &L)
}

fn type_str(e: &mut Editor, s: &str) {
    for c in s.chars() {
        e.insert_text(&c.to_string());
    }
}

#[test]
fn typing_undo_redo_restore_text_and_selections() {
    let mut e = editor("fn |");
    type_str(&mut e, "main");
    assert_eq!(show(&e), "fn main|");
    assert!(e.is_dirty());
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "fn |");
    assert!(!e.is_dirty());
    run(&mut e, Command::Redo);
    assert_eq!(show(&e), "fn main|");
}

#[test]
fn a_cursor_move_breaks_the_typing_group() {
    let mut e = editor("|");
    type_str(&mut e, "ab");
    run(&mut e, Command::Move { movement: Movement::Left, select: false });
    run(&mut e, Command::Move { movement: Movement::Right, select: false });
    type_str(&mut e, "cd");
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "ab|");
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "|");
}

#[test]
fn the_group_timeout_uses_the_editor_clock() {
    let t0 = Instant::now();
    let mut e = editor("|");
    e.set_now(Some(t0));
    type_str(&mut e, "a");
    e.set_now(Some(t0 + Duration::from_millis(2000)));
    type_str(&mut e, "b");
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "a|");
}

#[test]
fn newline_paste_and_commands_are_their_own_steps() {
    let mut e = editor("fn a() {|}");
    run(&mut e, Command::Newline);
    assert_eq!(show(&e), "fn a() {\n    |\n}");
    type_str(&mut e, "x");
    run(&mut e, Command::Paste("1\r\n2".into()));
    assert_eq!(show(&e), "fn a() {\n    x1\n2|\n}", "pasted CRLF is normalised");
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "fn a() {\n    x|\n}");
    run(&mut e, Command::Undo);
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "fn a() {|}");
}

#[test]
fn change_edits_describe_the_rope_change() {
    let mut e = editor("ab\n|cd\nef|");
    let out = e.insert_text("X\nY");
    assert_eq!(e.buffer().to_string(), "ab\nX\nYcd\nefX\nY");
    assert_eq!(out.edits.len(), 2);
    // Back to front: the edit at the end first.
    assert_eq!(out.edits[0].start_pos, Point::new(2, 2));
    assert_eq!(out.edits[0].new_end_pos, Point::new(3, 1));
    assert_eq!(out.edits[1].start_pos, Point::new(1, 0));
    let undo = run(&mut e, Command::Undo);
    assert_eq!(undo.edits.len(), 2);
    assert_eq!(e.buffer().to_string(), "ab\ncd\nef");
}

#[test]
fn auto_close_overtype_and_pair_backspace_through_the_editor() {
    let mut e = editor("let s = |;");
    type_str(&mut e, "\"");
    assert_eq!(show(&e), "let s = \"|\";");
    type_str(&mut e, "hi\"");
    assert_eq!(show(&e), "let s = \"hi\"|;", "the auto-inserted quote is overtyped");
    let mut e = editor("f|");
    type_str(&mut e, "(");
    assert_eq!(show(&e), "f(|)");
    run(&mut e, Command::Backspace);
    assert_eq!(show(&e), "f|", "the empty auto pair goes as a whole");
    type_str(&mut e, "(");
    assert_eq!(e.auto_closed().pairs(), &[(1, 2)]);
    run(&mut e, Command::Move { movement: Movement::Right, select: false });
    assert!(e.auto_closed().pairs().is_empty(), "the caret left the pair");
    run(&mut e, Command::Move { movement: Movement::Left, select: false });
    run(&mut e, Command::Backspace);
    assert_eq!(show(&e), "f|)", "a pair we no longer track: only the opening char goes");
}

#[test]
fn select_next_occurrence_like_cmd_d() {
    let mut e = editor("ab|c x abc abcd abc");
    run(&mut e, Command::SelectNextOccurrence);
    assert_eq!(show(&e), "‹abc› x abc abcd abc");
    run(&mut e, Command::SelectNextOccurrence);
    assert_eq!(show(&e), "‹abc› x ‹abc› abcd abc");
    run(&mut e, Command::SelectNextOccurrence);
    assert_eq!(show(&e), "‹abc› x ‹abc› abcd ‹abc›", "whole words only, from a caret");
    let out = run(&mut e, Command::SelectNextOccurrence);
    assert!(!out.selections_changed, "everything is selected");
    // From a selection: substrings count, and touching matches stay apart.
    let mut e = editor("‹ab›abab");
    run(&mut e, Command::SelectNextOccurrence);
    run(&mut e, Command::SelectNextOccurrence);
    assert_eq!(e.selections().len(), 3);
    assert_eq!(show(&e), "‹ab›‹ab›‹ab›");
}

#[test]
fn select_all_occurrences_and_collapse() {
    let mut e = editor("x |foo foo.bar food foo");
    run(&mut e, Command::SelectAllOccurrences);
    assert_eq!(show(&e), "x ‹foo› ‹foo›.bar food ‹foo›");
    assert_eq!(e.selections().primary().range(), 2..5);
    run(&mut e, Command::Collapse);
    assert_eq!(show(&e), "x ‹foo› foo.bar food foo");
    run(&mut e, Command::Collapse);
    assert_eq!(show(&e), "x foo| foo.bar food foo");
}

#[test]
fn add_cursor_above_and_below() {
    let mut e = editor("abcd\nab\nab|cd");
    run(&mut e, Command::AddCursorAbove);
    assert_eq!(show(&e), "abcd\nab|\nab|cd");
    assert_eq!(e.selections().primary().head, 7);
    run(&mut e, Command::AddCursorAbove);
    assert_eq!(show(&e), "ab|cd\nab|\nab|cd", "the goal column survives the short line");
    let out = run(&mut e, Command::AddCursorAbove);
    assert!(!out.selections_changed);
    run(&mut e, Command::Collapse);
    assert_eq!(show(&e), "ab|cd\nab\nabcd");
}

#[test]
fn column_selection() {
    let mut e = editor("|abcdef\nab\nabcdef\n\tx");
    e.column_select((0, 1), (2, 4));
    assert_eq!(show(&e), "a‹bcd›ef\na‹b›\na‹bcd›ef\n\tx", "the short line is clamped");
    e.column_select((0, 3), (2, 5));
    assert_eq!(show(&e), "abc‹de›f\nab\nabc‹de›f\n\tx", "lines shorter than the left column are skipped");
    e.column_select((3, 4), (3, 4));
    assert_eq!(show(&e), "abcdef\nab\nabcdef\n\t|x");
}

#[test]
fn copy_and_cut() {
    let mut e = editor("one\ntw|o\nthree");
    assert_eq!(e.copy_text(), "two\n");
    let out = run(&mut e, Command::Cut);
    assert_eq!(out.clipboard.as_deref(), Some("two\n"));
    assert_eq!(show(&e), "one\n|three");
    let mut e = editor("‹a›b ‹c›d");
    assert_eq!(e.copy_text(), "a\nc");
    run(&mut e, Command::Cut);
    assert_eq!(show(&e), "|b |d");
}

#[test]
fn multi_cursor_paste_spreads_lines() {
    let mut e = editor("|\n|\n|");
    run(&mut e, Command::Paste("a\nb\nc\n".into()));
    assert_eq!(show(&e), "a|\nb|\nc|");
    let mut e = editor("|\n|");
    run(&mut e, Command::Paste("x\ny\nz".into()));
    assert_eq!(e.buffer().to_string(), "x\ny\nz\nx\ny\nz");
}

#[test]
fn line_commands_through_the_editor() {
    let mut e = editor("a\nb|\nc");
    run(&mut e, Command::MoveLinesUp);
    assert_eq!(show(&e), "b|\na\nc");
    run(&mut e, Command::CopyLinesDown);
    assert_eq!(show(&e), "b\nb|\na\nc");
    run(&mut e, Command::DeleteLines);
    assert_eq!(show(&e), "b\na|\nc");
    run(&mut e, Command::Duplicate);
    run(&mut e, Command::ToggleLineComment);
    assert_eq!(show(&e), "b\na\n// a|\nc");
    run(&mut e, Command::SelectLine);
    assert_eq!(show(&e), "b\na\n‹// a\n›c");
    run(&mut e, Command::JoinLines);
    assert_eq!(show(&e), "b\na\n‹// a ›c", "the end stays before c");
    for _ in 0..6 {
        run(&mut e, Command::Undo);
    }
    assert_eq!(e.buffer().to_string(), "a\nb\nc");
}

#[test]
fn tabs_and_outdent() {
    let mut e = editor("‹a\nb›");
    run(&mut e, Command::Tab);
    assert_eq!(show(&e), "‹    a\n    b›");
    run(&mut e, Command::Outdent);
    assert_eq!(show(&e), "‹a\nb›");
    let mut e = editor("x|");
    run(&mut e, Command::Tab);
    assert_eq!(show(&e), "x   |");
    // ⌘] indents the line from a caret, the caret moving along.
    let mut e = editor("x|");
    run(&mut e, Command::Indent);
    assert_eq!(show(&e), "    x|");
}

#[test]
fn ime_composition_is_one_undo_step() {
    let mut e = editor("a|");
    e.set_marked_text("ㅎ", None);
    assert_eq!(e.marked_range(), Some(1..4));
    e.set_now(Some(Instant::now() + Duration::from_secs(5)));
    e.set_marked_text("하", None);
    e.set_marked_text("한", None);
    assert_eq!(show(&e), "a한|");
    e.insert_text("한");
    assert_eq!(e.marked_range(), None);
    assert_eq!(show(&e), "a한|");
    type_str(&mut e, "b");
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "a한|");
    run(&mut e, Command::Undo);
    assert_eq!(show(&e), "a|", "the whole composition undoes at once");
}

#[test]
fn ime_composition_at_every_cursor_and_cancel() {
    let mut e = editor("|x|");
    e.set_marked_text("ab", Some(1..1));
    assert_eq!(show(&e), "a|bxa|b");
    e.set_marked_text("", None);
    assert_eq!(show(&e), "|x|");
    assert_eq!(e.marked_range(), None);
    e.replace_and_mark_text_in_range(Some(0..1), "é", None);
    assert_eq!(show(&e), "é|");
    e.unmark_text();
    e.replace_text_in_range(Some(0..2), "e");
    assert_eq!(show(&e), "e|");
}

#[test]
fn find_and_replace_through_the_editor() {
    let mut e = editor("|foo bar foo");
    let s = Searcher::new(&Query::literal("foo")).unwrap();
    let c = CancelToken::new();
    e.find_next(&s, &c);
    assert_eq!(show(&e), "‹foo› bar foo");
    e.replace_current(&s, "baz", &c);
    assert_eq!(show(&e), "baz bar ‹foo›");
    e.find_prev(&s, &c);
    assert_eq!(show(&e), "baz bar ‹foo›", "the only match left");
    let mut e = editor("|a1 a2 a3");
    let re = Searcher::new(&Query { pattern: r"a(\d)".into(), regex: true, case_sensitive: true, whole_word: false }).unwrap();
    e.replace_all(&re, "b$1", &c).unwrap();
    assert_eq!(e.buffer().to_string(), "b1 b2 b3");
    run(&mut e, Command::Undo);
    assert_eq!(e.buffer().to_string(), "a1 a2 a3", "replace all is one step");
}

#[test]
fn read_only_blocks_edits_but_not_moves() {
    let mut e = editor("ab|");
    e.set_read_only(true);
    assert!(!e.insert_text("x").text_changed());
    assert!(!run(&mut e, Command::Backspace).text_changed());
    assert!(run(&mut e, Command::Move { movement: Movement::Left, select: false }).selections_changed);
    assert_eq!(e.buffer().to_string(), "ab");
}

#[test]
fn folds_toggle_hide_cursors_and_open_on_moves_and_edits() {
    let mut e = editor("fn a() {\n    |x\n    y\n}\n");
    let ranges = crate::folding::compute_fold_ranges(e.rope(), e.version(), 4, false, &CancelToken::new()).unwrap();
    assert!(e.set_fold_ranges(ranges.clone()) || e.fold_ranges().ranges == ranges.ranges);
    let out = run(&mut e, Command::ToggleFold);
    assert!(out.folds_changed);
    assert!(e.folds().is_folded(0));
    assert_eq!(show(&e), "fn a() {|\n    x\n    y\n}\n", "the cursor moves out of the fold");
    let out = run(&mut e, Command::Move { movement: Movement::Right, select: false });
    assert!(out.folds_changed && e.folds().is_empty(), "moving into the fold opens it");
    run(&mut e, Command::FoldAll);
    assert!(e.folds().is_folded(0));
    let at = e.buffer().line_start(2) + 4;
    let out = e.set_selections(Selections::caret(at));
    assert!(out.folds_changed);
    run(&mut e, Command::FoldAll);
    run(&mut e, Command::UnfoldAll);
    assert!(e.folds().is_empty());
    // A gutter click folds a line away from the cursor, which stays put.
    e.set_selections(Selections::caret(e.buffer().len()));
    let out = e.toggle_fold_line(0);
    assert!(out.folds_changed && e.folds().is_folded(0));
    assert_eq!(e.selections().primary().head, e.buffer().len());
    assert!(e.toggle_fold_line(1).folds_changed && e.folds().is_empty(), "a line inside the range unfolds it");
    // Stale ranges are ignored.
    assert!(!e.set_fold_ranges(FoldRanges { version: e.version() + 1, ranges: vec![FoldRange::new(0, 1)] }));
}

#[test]
fn cached_fold_ranges_follow_edits_until_fresh_ones_land() {
    let mut e = editor("a\nfn x() {\n    |y\n}\n");
    let r = crate::folding::compute_fold_ranges(e.rope(), e.version(), 4, false, &CancelToken::new()).unwrap();
    let stale = r.clone();
    assert!(!e.set_fold_ranges(r));
    e.set_selections(Selections::caret(0));
    e.insert_text("\n");
    assert_eq!(e.fold_ranges().ranges, vec![FoldRange::new(2, 3)], "shifted with the new line");
    assert!(!e.set_fold_ranges(stale), "a result for an older version is ignored");
    e.set_selections(Selections::caret(e.buffer().line_start(2)));
    run(&mut e, Command::ToggleFold);
    assert!(e.folds().is_folded(2));
    run(&mut e, Command::Undo);
    assert_eq!(e.fold_ranges().ranges, vec![FoldRange::new(1, 2)], "undo shifts them back");
}

#[test]
fn save_state_and_line_endings() {
    let mut e = Editor::new("a\r\nb", Settings::default());
    assert!(!e.is_dirty());
    e.insert_text("x");
    assert!(e.is_dirty());
    assert_eq!(e.text_for_save(), "xa\r\nb");
    e.mark_saved();
    assert!(!e.is_dirty());
    let out = e.reload("new\r\ntext\r\n");
    assert!(out.text_changed());
    assert!(!e.is_dirty());
    assert!(!e.history().can_undo());
    assert_eq!(e.text_for_save(), "new\r\ntext\r\n");
}

#[test]
fn trim_and_bracket_jump() {
    let mut e = editor("a  \nb (x)|  ");
    run(&mut e, Command::TrimTrailingWhitespace);
    assert_eq!(show(&e), "a\nb (x)|");
    run(&mut e, Command::JumpToBracket);
    assert_eq!(show(&e), "a\nb |(x)");
    run(&mut e, Command::SelectAll);
    assert_eq!(show(&e), "‹a\nb (x)›");
}

/// A tiny deterministic generator, so the property test needs no dependency.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

/// Applies tree-sitter-style edits to a byte oracle, checking each edit's points against it. The inserted
/// text isn't in a `ChangeEdit`, so it goes in as unknown bytes shaped by `new_end_pos` (its line breaks and
/// last column), which keeps points after it exact; points inside unknown bytes (a later undo step editing an
/// earlier one's text) aren't checked. At the end every known byte must equal the real text, and the oracle
/// takes the real text.
fn apply_to_oracle(oracle: &mut String, edits: &[ChangeEdit], after: &str) {
    let mut bytes = std::mem::take(oracle).into_bytes();
    let mut unknown = vec![false; bytes.len()];
    let point_of = |b: &[u8], at: usize| {
        let row = b[..at].iter().filter(|&&c| c == b'\n').count();
        Point::new(row, at - b[..at].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1))
    };
    for ce in edits {
        assert!(ce.start_byte <= ce.old_end_byte && ce.old_end_byte <= bytes.len(), "{ce:?} out of bounds");
        let inside = |u: &[bool], at: usize| at > 0 && at < u.len() && u[at - 1] && u[at];
        if !inside(&unknown, ce.start_byte) {
            assert_eq!(point_of(&bytes, ce.start_byte), ce.start_pos, "{ce:?}");
        }
        if !inside(&unknown, ce.old_end_byte) {
            assert_eq!(point_of(&bytes, ce.old_end_byte), ce.old_end_pos, "{ce:?}");
        }
        let len = ce.new_end_byte - ce.start_byte;
        let rows = ce.new_end_pos.row - ce.start_pos.row;
        let mut fill = Vec::with_capacity(len);
        if rows == 0 {
            assert_eq!(ce.new_end_pos.column, ce.start_pos.column + len, "{ce:?}");
            fill.resize(len, b'?');
        } else {
            let col = ce.new_end_pos.column;
            assert!(len >= rows + col, "{ce:?}");
            fill.resize(len - rows - col, b'?');
            fill.extend(std::iter::repeat_n(b'\n', rows));
            fill.extend(std::iter::repeat_n(b'?', col));
        }
        bytes.splice(ce.start_byte..ce.old_end_byte, fill);
        unknown.splice(ce.start_byte..ce.old_end_byte, std::iter::repeat_n(true, len));
    }
    assert_eq!(bytes.len(), after.len());
    for (i, ((o, a), u)) in bytes.iter().zip(after.as_bytes()).zip(&unknown).enumerate() {
        assert!(*u || o == a, "byte {i} differs");
    }
    *oracle = after.to_owned();
}

/// Selections without goals (anchor, head pairs and the primary index), for comparing states.
type SelKey = (Vec<(usize, usize)>, usize);

fn sel_key(s: &Selections) -> SelKey {
    (s.iter().map(|x| (x.anchor, x.head)).collect(), s.primary_index())
}

#[test]
fn random_commands_keep_everything_consistent() {
    use crate::display_map::DisplayMap;
    let cmds = [
        Command::Backspace,
        Command::Delete,
        Command::Newline,
        Command::Tab,
        Command::Outdent,
        Command::DeleteWordLeft,
        Command::MoveLinesUp,
        Command::MoveLinesDown,
        Command::CopyLinesDown,
        Command::DeleteLines,
        Command::JoinLines,
        Command::Duplicate,
        Command::ToggleLineComment,
        Command::ToggleBlockComment,
        Command::AddCursorBelow,
        Command::SelectNextOccurrence,
        Command::Move { movement: Movement::WordRight, select: true },
        Command::Move { movement: Movement::Up, select: false },
        Command::Move { movement: Movement::Down, select: true },
        Command::Collapse,
        Command::Cut,
        Command::Undo,
        Command::Redo,
        Command::ToggleFold,
        Command::FoldAll,
    ];
    let texts = ["a", "(", ")", "\"", "{", "}", " ", "ж", "😀", "x y", "\n", "    "];
    for seed in 0..40 {
        let mut e = editor("fn main() {\n    let x = 1;|\n    if x {\n        y();\n    }\n}\n");
        let mut rng = Lcg(seed * 7919 + 1);
        // Every (text, selections) an undo or redo may come back to.
        let mut states: Vec<(String, SelKey)> = vec![(e.buffer().to_string(), sel_key(e.selections()))];
        let mut oracle = e.buffer().to_string();
        let mut map = DisplayMap::new(e.buffer(), 4);
        map.set_wrap(e.buffer(), Some(12), 4);
        let mut changes = 0;
        for step in 0..150 {
            let before = e.buffer().to_string();
            let sels_before = sel_key(e.selections());
            if rng.next(5) == 0 {
                let r = crate::folding::compute_fold_ranges(e.rope(), e.version(), 4, false, &CancelToken::new()).unwrap();
                e.set_fold_ranges(r);
            }
            let cmd = cmds[rng.next(cmds.len())].clone();
            let branch = rng.next(4);
            let is_history = branch >= 2 && matches!(cmd, Command::Undo | Command::Redo);
            let out = match branch {
                0 => e.insert_text(texts[rng.next(texts.len())]),
                1 => {
                    let at = e.buffer().clamp(rng.next(e.buffer().len() + 1));
                    let other = e.buffer().clamp(rng.next(e.buffer().len() + 1));
                    e.set_selections(Selections::new(vec![Selection::new(at, at), Selection::new(other, at.max(other))], 0))
                }
                _ => run(&mut e, cmd.clone()),
            };
            let after = e.buffer().to_string();
            assert_eq!(oracle, before, "seed {seed} step {step}");
            apply_to_oracle(&mut oracle, &out.edits, &after);
            for s in e.selections().iter() {
                assert!(s.anchor <= after.len() && s.head <= after.len(), "seed {seed} step {step}: {s:?} out of bounds");
                assert!(after.is_char_boundary(s.anchor) && after.is_char_boundary(s.head));
            }
            e.buffer().rope().assert_invariants();
            if out.text_changed() {
                changes += 1;
                if is_history {
                    let key = (after.clone(), sel_key(e.selections()));
                    assert!(states.contains(&key), "seed {seed} step {step}: {cmd:?} came back to an unknown state {key:?}");
                } else {
                    states.push((before, sels_before));
                    states.push((after.clone(), sel_key(e.selections())));
                }
            }
            // The view's display map, updated incrementally, matches a rebuild.
            map.apply_edits(e.buffer(), &out.edits);
            map.set_folds(e.folds());
            let mut fresh = DisplayMap::new(e.buffer(), 4);
            fresh.set_wrap(e.buffer(), Some(12), 4);
            fresh.set_folds(e.folds());
            assert_eq!(map.row_count(), fresh.row_count(), "seed {seed} step {step}");
            assert_eq!(map.rows(e.buffer(), 0..usize::MAX), fresh.rows(e.buffer(), 0..usize::MAX), "seed {seed} step {step}");
            for line in 0..e.buffer().line_count() {
                assert_eq!(map.line_to_row(line), fresh.line_to_row(line));
            }
            for s in e.selections().iter() {
                assert!(!e.folds().is_line_hidden(e.buffer().line_of(s.head)), "seed {seed} step {step}: a cursor in a fold");
            }
        }
        assert!(changes > 30, "seed {seed}: only {changes} edits");
        // Undo everything, then redo everything: every state on the way is one seen before.
        // Undo commands in the mix may have left redo steps: go to the tip first.
        while e.history().can_redo() {
            let out = e.redo();
            let after = e.buffer().to_string();
            apply_to_oracle(&mut oracle, &out.edits, &after);
        }
        let last = (e.buffer().to_string(), sel_key(e.selections()));
        while e.history().can_undo() {
            let out = e.undo();
            let after = e.buffer().to_string();
            apply_to_oracle(&mut oracle, &out.edits, &after);
            assert!(states.contains(&(after, sel_key(e.selections()))), "seed {seed}: undo came back to an unknown state");
        }
        assert_eq!(e.buffer().to_string(), states[0].0, "seed {seed}");
        while e.history().can_redo() {
            let out = e.redo();
            let after = e.buffer().to_string();
            apply_to_oracle(&mut oracle, &out.edits, &after);
            assert!(states.contains(&(after, sel_key(e.selections()))), "seed {seed}: redo came back to an unknown state");
        }
        assert_eq!(e.buffer().to_string(), last.0, "seed {seed}: redo all comes back");
    }
}

