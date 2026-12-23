//! The Code editor's key bindings (VS Code's macOS defaults) as a plain table, and how each key becomes an
//! `sg-editor` [`Command`] or a view action. The view binds every entry in the `CodeEditor` key context.

use serde::Deserialize;
use sg_editor::{Command, Movement};

/// A cursor movement as a key names it (pages take their size from the view).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Mv {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    Up,
    Down,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
}

/// What a key does in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Key {
    /// A movement; `true` is the shift (select) variant.
    Move(Mv, bool),
    AddCursorAbove,
    AddCursorBelow,
    SelectNextOccurrence,
    SelectAllOccurrences,
    SelectAll,
    SelectLine,
    JumpToBracket,
    Newline,
    Tab,
    Indent,
    Outdent,
    Backspace,
    Delete,
    DeleteWordLeft,
    DeleteWordRight,
    DeleteToLineStart,
    DeleteToLineEnd,
    MoveLinesUp,
    MoveLinesDown,
    CopyLinesUp,
    CopyLinesDown,
    DeleteLines,
    JoinLines,
    Duplicate,
    ToggleLineComment,
    ToggleBlockComment,
    Undo,
    Redo,
    FoldAll,
    UnfoldAll,
    // The view's own (clipboard, find, the fold keys that look at the fold state first, Esc).
    Copy,
    Cut,
    Paste,
    Escape,
    Fold,
    Unfold,
    Find,
    Replace,
    FindNext,
    FindPrev,
    /// Open the completion popup (with a completion provider).
    Complete,
}

use Key::*;
use Mv::*;

/// Every binding: (keystrokes as gpui parses them, key).
pub const KEYMAP: &[(&str, Key)] = &[
    ("left", Move(Left, false)),
    ("right", Move(Right, false)),
    ("up", Move(Up, false)),
    ("down", Move(Down, false)),
    ("shift-left", Move(Left, true)),
    ("shift-right", Move(Right, true)),
    ("shift-up", Move(Up, true)),
    ("shift-down", Move(Down, true)),
    ("alt-left", Move(WordLeft, false)),
    ("alt-right", Move(WordRight, false)),
    ("alt-shift-left", Move(WordLeft, true)),
    ("alt-shift-right", Move(WordRight, true)),
    ("cmd-left", Move(LineStart, false)),
    ("cmd-right", Move(LineEnd, false)),
    ("cmd-shift-left", Move(LineStart, true)),
    ("cmd-shift-right", Move(LineEnd, true)),
    ("home", Move(LineStart, false)),
    ("end", Move(LineEnd, false)),
    ("shift-home", Move(LineStart, true)),
    ("shift-end", Move(LineEnd, true)),
    ("ctrl-a", Move(LineStart, false)),
    ("ctrl-e", Move(LineEnd, false)),
    ("cmd-up", Move(DocStart, false)),
    ("cmd-down", Move(DocEnd, false)),
    ("cmd-shift-up", Move(DocStart, true)),
    ("cmd-shift-down", Move(DocEnd, true)),
    ("cmd-home", Move(DocStart, false)),
    ("cmd-end", Move(DocEnd, false)),
    ("cmd-shift-home", Move(DocStart, true)),
    ("cmd-shift-end", Move(DocEnd, true)),
    ("pageup", Move(PageUp, false)),
    ("pagedown", Move(PageDown, false)),
    ("shift-pageup", Move(PageUp, true)),
    ("shift-pagedown", Move(PageDown, true)),
    ("cmd-a", SelectAll),
    ("cmd-l", SelectLine),
    ("cmd-d", SelectNextOccurrence),
    ("cmd-shift-l", SelectAllOccurrences),
    ("alt-cmd-up", AddCursorAbove),
    ("alt-cmd-down", AddCursorBelow),
    ("cmd-shift-\\", JumpToBracket),
    ("enter", Newline),
    ("shift-enter", Newline),
    ("tab", Tab),
    ("shift-tab", Outdent),
    ("cmd-]", Indent),
    ("cmd-[", Outdent),
    ("backspace", Backspace),
    ("shift-backspace", Backspace),
    ("ctrl-h", Backspace),
    ("delete", Delete),
    ("ctrl-d", Delete),
    ("alt-backspace", DeleteWordLeft),
    ("alt-delete", DeleteWordRight),
    ("cmd-backspace", DeleteToLineStart),
    ("cmd-delete", DeleteToLineEnd),
    ("ctrl-k", DeleteToLineEnd),
    ("alt-up", MoveLinesUp),
    ("alt-down", MoveLinesDown),
    ("alt-shift-up", CopyLinesUp),
    ("alt-shift-down", CopyLinesDown),
    ("cmd-shift-k", DeleteLines),
    ("ctrl-j", JoinLines),
    ("cmd-shift-d", Duplicate),
    ("cmd-/", ToggleLineComment),
    ("alt-shift-a", ToggleBlockComment),
    ("cmd-z", Undo),
    ("cmd-shift-z", Redo),
    ("cmd-y", Redo),
    ("alt-cmd-[", Fold),
    ("alt-cmd-]", Unfold),
    ("cmd-k cmd-0", FoldAll),
    ("cmd-k cmd-j", UnfoldAll),
    ("cmd-c", Copy),
    ("cmd-x", Cut),
    ("cmd-v", Paste),
    ("escape", Escape),
    ("cmd-f", Find),
    ("alt-cmd-f", Replace),
    ("cmd-g", FindNext),
    ("cmd-shift-g", FindPrev),
    ("ctrl-space", Complete),
];

/// The model command of a key, `None` for the view's own keys. Page moves go `page_rows` display rows.
pub fn command(key: Key, page_rows: usize) -> Option<Command> {
    let page = page_rows.max(1);
    Some(match key {
        Move(m, select) => {
            let movement = match m {
                Left => Movement::Left,
                Right => Movement::Right,
                WordLeft => Movement::WordLeft,
                WordRight => Movement::WordRight,
                LineStart => Movement::LineStart,
                LineEnd => Movement::LineEnd,
                Up => Movement::Up,
                Down => Movement::Down,
                PageUp => Movement::PageUp(page),
                PageDown => Movement::PageDown(page),
                DocStart => Movement::DocStart,
                DocEnd => Movement::DocEnd,
            };
            Command::Move { movement, select }
        }
        AddCursorAbove => Command::AddCursorAbove,
        AddCursorBelow => Command::AddCursorBelow,
        SelectNextOccurrence => Command::SelectNextOccurrence,
        SelectAllOccurrences => Command::SelectAllOccurrences,
        SelectAll => Command::SelectAll,
        SelectLine => Command::SelectLine,
        JumpToBracket => Command::JumpToBracket,
        Newline => Command::Newline,
        Tab => Command::Tab,
        Indent => Command::Indent,
        Outdent => Command::Outdent,
        Backspace => Command::Backspace,
        Delete => Command::Delete,
        DeleteWordLeft => Command::DeleteWordLeft,
        DeleteWordRight => Command::DeleteWordRight,
        DeleteToLineStart => Command::DeleteToLineStart,
        DeleteToLineEnd => Command::DeleteToLineEnd,
        MoveLinesUp => Command::MoveLinesUp,
        MoveLinesDown => Command::MoveLinesDown,
        CopyLinesUp => Command::CopyLinesUp,
        CopyLinesDown => Command::CopyLinesDown,
        DeleteLines => Command::DeleteLines,
        JoinLines => Command::JoinLines,
        Duplicate => Command::Duplicate,
        ToggleLineComment => Command::ToggleLineComment,
        ToggleBlockComment => Command::ToggleBlockComment,
        Undo => Command::Undo,
        Redo => Command::Redo,
        FoldAll => Command::FoldAll,
        UnfoldAll => Command::UnfoldAll,
        Copy | Cut | Paste | Escape | Fold | Unfold | Find | Replace | FindNext | FindPrev | Complete => return None,
    })
}

/// Whether a key may change the text (refused up front in a read-only editor, except for undo bookkeeping).
pub fn edits_text(key: Key) -> bool {
    !matches!(
        key,
        Move(..)
            | AddCursorAbove
            | AddCursorBelow
            | SelectNextOccurrence
            | SelectAllOccurrences
            | SelectAll
            | SelectLine
            | JumpToBracket
            | FoldAll
            | UnfoldAll
            | Copy
            | Escape
            | Fold
            | Unfold
            | Find
            | Replace
            | FindNext
            | FindPrev
            | Complete
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_keystroke_is_bound_once() {
        let mut seen = std::collections::HashSet::new();
        for (ks, _) in KEYMAP {
            assert!(seen.insert(*ks), "{ks} is bound twice");
        }
    }

    #[test]
    fn keys_map_to_model_commands() {
        let find = |ks: &str| KEYMAP.iter().find(|(k, _)| *k == ks).map(|(_, key)| *key).unwrap();
        assert_eq!(command(find("alt-shift-right"), 30), Some(Command::Move { movement: Movement::WordRight, select: true }));
        assert_eq!(command(find("pagedown"), 30), Some(Command::Move { movement: Movement::PageDown(30), select: false }));
        assert_eq!(command(find("pageup"), 0), Some(Command::Move { movement: Movement::PageUp(1), select: false }), "a page is a row at least");
        assert_eq!(command(find("cmd-]"), 1), Some(Command::Indent));
        assert_eq!(command(find("cmd-shift-d"), 1), Some(Command::Duplicate));
        assert_eq!(command(find("cmd-k cmd-0"), 1), Some(Command::FoldAll));
        assert_eq!(command(find("cmd-c"), 1), None, "copy is the view's");
        assert_eq!((command(find("ctrl-space"), 1), edits_text(find("ctrl-space"))), (None, false), "completion is the view's");
        assert!(edits_text(find("cmd-x")) && !edits_text(find("cmd-c")) && !edits_text(find("cmd-d")));
    }

    #[test]
    fn the_vs_code_basics_are_bound() {
        for ks in ["cmd-z", "cmd-shift-z", "cmd-d", "cmd-shift-l", "alt-cmd-up", "alt-up", "alt-shift-down", "cmd-shift-k", "cmd-l", "cmd-backspace", "alt-backspace", "cmd-/", "alt-shift-a", "cmd-shift-\\", "alt-cmd-[", "cmd-f", "alt-cmd-f", "cmd-g", "escape", "tab", "shift-tab"] {
            assert!(KEYMAP.iter().any(|(k, _)| *k == ks), "{ks} is not bound");
        }
    }
}
