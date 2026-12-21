# Code pane: the IDE pane rebuilt with our own editor and a richer explorer

The Code pane was built in `src/code/` next to the old IDE pane (`src/ide/`, kept as it was by the user's decision
of 2026-12-15) and offered as "Code" in the pane picker. On 2026-12-21 the user asked to keep only the new pane:
the old IDE pane is gone, every `ide` container opens in the Code pane (the picker has one "IDE" entry), and the
workspace's SFTP sync (tree Push / Pull, synced files in green) is wired to it. `src/ide/` keeps only what is
shared: `IdeState`, file languages, the editor font, and comment / duplicate for the SFTP pane's remote editor.

Containers stay `ide` with the same `ideState`, so the Electron app keeps opening them as its IDE. Those made as
"Code" carry `extra.ideEngine = "code"`, which Lite no longer reads.

Inspired by [rscode](https://github.com/rokartur/rscode) (VS Code ported to GPUI, Apache-2.0): we take its split
of plain-data models from GPUI views, and VS Code's behaviour as the reference. We do not copy its code. It
targets gpui-fast's retained mode and its own workbench; we are on gpui-pre. Code that is adapted closely gets a
`// Adapted from rscode <path> (Apache-2.0)` line and an entry in `NOTICE`.

The user's choices (2026-12-15): our own editor replacing gpui-component's `Editor` in the IDE pane, with
VS Code-style editing, find and replace, folding and indent guides, and a minimap. The explorer gets keyboard
work and multi-selection, inline create plus drag-and-drop, natural sort plus file nesting, and find-in-tree.

## Rules that hold throughout

- **The large-file rules stay** (from the old `src/ide/mod.rs`, commit f8d42e7; now in `src/code/pane.rs`). Files over 512 KB load off the UI thread.
  Files over 2 MB, or with a line over 4,000 characters, open without soft wrap. Files over 16 MB open as plain
  text, with no tree-sitter. A line over 100,000 characters makes the file read-only. Files over 50 MB don't
  open. The new editor must also keep per-frame and per-keystroke work proportional to the visible lines. Find,
  longest-line measurement and parsing run in the background and can be cancelled.
- **IME works:** the user types Ukrainian, and marked text goes through `EntityInputHandler`.
- **The IDE pane's behaviour is the model where it has one, and wins over VS Code's.** A single click opens a file pinned and Space previews it.
  Closing a dirty tab saves it. Files changed on disk reload unless they have edits. The `IdeState` and
  `TabState` JSON stay as they are.
- **Nothing in `src/ide/` changes**, nor do the other users of gpui-component's `Editor` (`sftp_pane.rs`
  RemoteEditor, `sql_pane`). Its picker entry shows by default since 2026-12-15 (the user asked for a build to try);
  `SPLITGRID_DEBUG_CODE_PANE=0` hides it.
- Syntax highlighting reuses gpui-component's `SyntaxHighlighter`. It is incremental, takes `InputEdit`s and a
  parse timeout, and is driven with `gpui_kit::component::input::Rope` (ropey 2).
- Hand-formatted at about 160 columns; never run `cargo fmt`.

## Stages

Each stage leaves the pane usable and ends in a commit.

1. **Explorer model** (`src/code/explorer/`, starting from a copy of `src/ide/tree.rs`).
   - Natural sort: `file2` before `file10`, case-insensitive, folders first.
   - VS Code's default file nesting patterns, with an expand arrow on the parent file.
   - Shift ranges taken from an anchor.
   - Clipboard operations (copy, cut, paste with a "name copy.ext" numbering). Deleting a selection.
   - Find-in-tree: type to filter, with matches highlighted.
   - Drag-and-drop moves.
   - All of it as plain functions with unit tests.
2. **Explorer UI.** Keys:
   - ⌫ and ⌘⌫ delete to the Trash;
   - ⌘C, ⌘X, ⌘V;
   - PgUp and PgDn;
   - typing starts find, Esc clears it.

   Also drag and drop between folders, a drop target highlight, and inline new file or folder at the focused row.
3. **Editor model** (`crates/sg-editor`, no GPUI). Unit tests for every part:
   - the buffer on ropey;
   - multi-cursor selections;
   - edits with an undo stack and its groups;
   - grapheme, word, line and page movement;
   - line operations: move, copy, delete, join, indent and outdent;
   - auto-closing pairs and overtype, auto-indent;
   - comment toggling (the logic of `src/ide/comment.rs`, which stays where it is);
   - bracket matching;
   - find and replace: literal, regex, case and whole word;
   - indentation folding ranges;
   - display rows over folds and monospace soft wrap.
4. **Code pane and editor view** (`src/code/`): the pane shell, with tabs and the large-file rules copied from
   `src/ide/mod.rs`, then the editor view in this order:
   1. lines, gutter, caret, scrolling, mouse and keys;
   2. IME;
   3. highlighting;
   4. the find widget;
   5. folding and indent guides;
   6. the minimap.
5. **Release.** The debug switch is removed and "Code" shows in the picker beside "IDE".

## Checklist before the release

Open, edit, save (⌘S), and save on close. Reload on change on disk. ⌘/ comment and ⌘⇧D duplicate. Undo and redo.
Copy, cut and paste. Select all. Font size and zoom. Read-only banner. Plain text past 16 MB. No soft wrap past
the limits. Background load with a progress state. Status bar `Ln, Col`. Preview tabs. Focus handling between
the tree and the editor. Ukrainian IME. A 50 MB file scrolls and types without stalls (ignored latency test in
release).
