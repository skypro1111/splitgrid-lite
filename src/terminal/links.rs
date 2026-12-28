//! Links in the terminal that ⌘-click opens: OSC 8 hyperlinks (CLIs print file
//! paths and URLs as these; Settings → Terminal can ask them to, see
//! `add_hyperlink_env`), else URLs and absolute paths in the text itself,
//! read across soft-wrapped rows (Electron's OSC8LinkProvider + UrlRegexProvider).
//! Relative paths (`src/app.rs`, `docs/a.md:12`) are links when the file exists
//! under the foreground job's folder or its repository root (`Bases`).

use std::path::PathBuf;
use std::sync::LazyLock;

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use regex::Regex;

/// A link under the pointer: what it points at, and the cells it spans (inclusive).
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub target: Target,
    pub start: Point,
    pub end: Point,
    /// Its cells row by row (line, first column, last column): a path joined
    /// across a break leaves out the blanks and the indent between its parts.
    pub rows: Vec<(Line, Column, Column)>,
}

impl Link {
    /// Whether the cell at `p` is part of the link (underlined while hovered).
    pub fn covers(&self, p: Point) -> bool {
        self.rows.iter().any(|&(line, from, to)| line == p.line && from <= p.column && p.column <= to)
    }
}

/// The row segments of the cells `cells` (in reading order).
fn segments(cells: impl IntoIterator<Item = Point>) -> Vec<(Line, Column, Column)> {
    let mut rows: Vec<(Line, Column, Column)> = Vec::new();
    for p in cells {
        match rows.last_mut() {
            Some((line, _, to)) if *line == p.line => *to = p.column,
            _ => rows.push((p.line, p.column, p.column)),
        }
    }
    rows
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    File(PathBuf),
}

/// The folders a relative path is looked up in, in order.
pub type Bases = [PathBuf];

/// A terminal's folder (its foreground job's cwd), then the repository root
/// above it: agents print paths relative to the root while running in a subfolder.
pub fn bases(cwd: Option<&str>) -> Vec<PathBuf> {
    let Some(cwd) = cwd.map(PathBuf::from).filter(|p| p.is_absolute()) else { return Vec::new() };
    let root = cwd.ancestors().skip(1).find(|d| d.join(".git").exists()).map(PathBuf::from);
    std::iter::once(cwd).chain(root).collect()
}

/// A program whose output comes from another machine (`ssh host`, mosh).
pub fn is_remote_client(program: &str) -> bool {
    matches!(program, "ssh" | "mosh" | "mosh-client" | "et" | "autossh" | "tsh")
}

/// The link at `point` (a grid point: scrollback lines are negative), if any,
/// all at once: the terminal view does the two halves apart (`hyperlink_at`
/// and `snapshot` on the main thread, `Snapshot::resolve` off it).
#[cfg(test)]
pub fn link_at<T: EventListener>(term: &Term<T>, point: Point, bases: &Bases) -> Option<Link> {
    hyperlink_at(term, point).or_else(|| snapshot(term, point)?.resolve(bases))
}

/// The OSC 8 hyperlink on the cell at `point`, spread over the neighbouring
/// cells (wrapped rows included) that carry the same one. Needs no disk.
pub fn hyperlink_at<T: EventListener>(term: &Term<T>, point: Point) -> Option<Link> {
    let grid = term.grid();
    let link = grid[point.line][point.column].hyperlink()?;
    let target = target(link.uri())?;
    let (top, bottom, last_col) = (Line(-(grid.history_size() as i32)), Line(grid.screen_lines() as i32 - 1), grid.columns() - 1);
    let prev = |p: Point| -> Option<Point> {
        match p.column.0 {
            0 if p.line > top => Some(Point::new(p.line - 1, Column(last_col))),
            0 => None,
            c => Some(Point::new(p.line, Column(c - 1))),
        }
    };
    let next = |p: Point| -> Option<Point> {
        match p.column.0 {
            c if c == last_col && p.line < bottom => Some(Point::new(p.line + 1, Column(0))),
            c if c == last_col => None,
            c => Some(Point::new(p.line, Column(c + 1))),
        }
    };
    // By URI: a link a program prints in pieces (one per row) gets a new id each time.
    let same = |p: Point| grid[p.line][p.column].hyperlink().is_some_and(|h| h.uri() == link.uri());
    let (mut start, mut end) = (point, point);
    while let Some(p) = prev(start).filter(|p| same(*p)) {
        start = p;
    }
    while let Some(p) = next(end).filter(|p| same(*p)) {
        end = p;
    }
    let rows = (start.line.0..=end.line.0)
        .map(|l| (Line(l), if l == start.line.0 { start.column } else { Column(0) }, if l == end.line.0 { end.column } else { Column(last_col) }))
        .collect();
    Some(Link { target, start, end, rows })
}

/// URLs, absolute (POSIX or Windows drive) or ~ paths, and words that may be relative paths, at the
/// start of the text or after a space, quote, bracket or comma. A path stops at a `:`
/// so `file.rs:12:3` and `C:\src\file.rs:12:3` open the file.
static TEXT_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[\s'"`(\[<{=,])((?:https?|file)://[^\s<>"'`]+|[A-Za-z]:[\\/][^\s<>"'`:|]+|(?:~[\\/]|/)[^\s<>"'`:|]+|[\w.][^\s<>"'`:|(){}\[\],]*)"#)
        .expect("link regex")
});

/// How many rows either side a path broken by the program itself is looked for.
const HARD_WRAP_ROWS: i32 = 2;
/// Longer soft-wrapped lines (minified output) aren't joined across hard breaks.
const HARD_WRAP_MAX_LINE: i32 = 16;

/// The rows around a point, copied out of the terminal: the text links there
/// are worked out from this off the main thread (`resolve`), since telling a
/// path from a word means asking the disk, which may be slow (a network mount).
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    point: Point,
    /// The logical line under the point: the rows the terminal soft-wrapped.
    first: Line,
    last: Line,
    /// The first row copied; up to HARD_WRAP_ROWS more either side of the
    /// logical line, for paths a program broke itself.
    top: Line,
    rows: Vec<SnapRow>,
}

#[derive(Clone, Debug, PartialEq)]
struct SnapRow {
    /// The row's chars (wide-char spacers left out, blanks as ' ') and their columns.
    cells: Vec<(char, Column)>,
    /// It soft-wraps into the next row.
    wraps: bool,
}

/// The text under `point` to look for a link in, unless it is a blank.
pub fn snapshot<T: EventListener>(term: &Term<T>, mut point: Point) -> Option<Snapshot> {
    let grid = term.grid();
    let (top, bottom, cols) = (Line(-(grid.history_size() as i32)), Line(grid.screen_lines() as i32 - 1), grid.columns());
    // The right half of a wide char is its left half.
    if point.column.0 > 0 && grid[point.line][point.column].flags.contains(Flags::WIDE_CHAR_SPACER) {
        point.column -= 1;
    }
    if matches!(grid[point.line][point.column].c, ' ' | '\0') {
        return None;
    }
    let wraps = |line: Line| grid[line][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let mut first = point.line;
    while first > top && wraps(first - 1) {
        first -= 1;
    }
    let mut last = point.line;
    while last < bottom && wraps(last) {
        last += 1;
    }
    let (from, to) = if last.0 - first.0 < HARD_WRAP_MAX_LINE {
        (Line((first.0 - HARD_WRAP_ROWS).max(top.0)), Line((last.0 + HARD_WRAP_ROWS).min(bottom.0)))
    } else {
        (first, last)
    };
    let rows = (from.0..=to.0)
        .map(|l| {
            let line = Line(l);
            let cells = (0..cols)
                .filter(|col| !grid[line][Column(*col)].flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER))
                .map(|col| {
                    let c = grid[line][Column(col)].c;
                    (if c == '\0' { ' ' } else { c }, Column(col))
                })
                .collect();
            SnapRow { cells, wraps: wraps(line) }
        })
        .collect();
    Some(Snapshot { point, first, last, top: from, rows })
}

/// A link's text and where it lies, before the disk says what it is.
struct Found {
    raw: String,
    cells: Vec<Point>,
}

impl Snapshot {
    /// The cell the text was taken around.
    pub fn point(&self) -> Point {
        self.point
    }

    /// The same rows (the pointer moved, the text didn't).
    pub fn same_text(&self, other: &Snapshot) -> bool {
        (self.first, self.last, self.top) == (other.first, other.last, other.top) && self.rows == other.rows
    }

    /// Whether the text under the point reads as a URL or path at all: decides,
    /// before the disk is asked, if a ⌘-click is the link's.
    pub fn has_candidate(&self) -> bool {
        self.found_in(self.first, self.last).is_some_and(|f| target(&f.raw).is_some() || may_be_relative(&f.raw))
    }

    /// The link under the point: in the logical line, or, for a path, across
    /// rows the program broke itself. Claude Code wraps its own output, so a
    /// long path arrives as two rows, the second indented: rows around the
    /// point are joined at such breaks without the blanks there, and the
    /// result counts only when that file exists. Asks the disk.
    pub fn resolve(&self, bases: &Bases) -> Option<Link> {
        let (first, last) = (self.first, self.last);
        let base = self.link_in(first, last, bases);
        let exists = |l: &Link| matches!(&l.target, Target::File(p) if p.exists());
        // Joined when the row alone gives no file, or only a folder (its file may be on the next row).
        let partial = |l: &Link| matches!(&l.target, Target::File(p) if !p.is_file());
        let bottom = Line(self.top.0 + self.rows.len() as i32 - 1);
        if last.0 - first.0 < HARD_WRAP_MAX_LINE && base.as_ref().is_none_or(partial) {
            let mut best: Option<Link> = None;
            for up in 0..=HARD_WRAP_ROWS {
                for down in 0..=HARD_WRAP_ROWS {
                    let (from, to) = (Line((first.0 - up).max(self.top.0)), Line((last.0 + down).min(bottom.0)));
                    if (from, to) == (first, last) {
                        continue;
                    }
                    let longer = |l: &Link, b: &Link| path_len(l) > path_len(b);
                    if let Some(l) = self.link_in(from, to, bases).filter(exists)
                        && best.as_ref().is_none_or(|b| longer(&l, b))
                    {
                        best = Some(l);
                    }
                }
            }
            if let Some(best) = best
                && base.as_ref().is_none_or(|b| path_len(&best) > path_len(b))
            {
                return Some(best);
            }
        }
        base
    }

    fn row(&self, line: Line) -> &SnapRow {
        &self.rows[(line.0 - self.top.0) as usize]
    }

    /// The link under the point in rows `first..=last`, its target found on disk.
    fn link_in(&self, first: Line, last: Line, bases: &Bases) -> Option<Link> {
        let found = self.found_in(first, last)?;
        let target = target(&found.raw).or_else(|| relative(&found.raw, bases))?;
        let (start, end) = (*found.cells.first()?, *found.cells.last()?);
        Some(Link { target, start, end, rows: segments(found.cells) })
    }

    /// The URL or path text under the point in rows `first..=last`, joined as
    /// one text: straight on at a soft wrap, without the blanks around it at a
    /// hard break. No disk.
    fn found_in(&self, first: Line, last: Line) -> Option<Found> {
        let mut chars: Vec<(char, Point)> = Vec::new();
        for l in first.0..=last.0 {
            let line = Line(l);
            let row = self.row(line).cells.iter().map(|&(c, col)| (c, Point::new(line, col)));
            let hard_break_before = line > first && !self.row(line - 1).wraps;
            if hard_break_before {
                while chars.last().is_some_and(|(c, _)| *c == ' ') {
                    chars.pop();
                }
                chars.extend(row.skip_while(|(c, _)| *c == ' '));
            } else {
                chars.extend(row);
            }
        }

        // The text, and the cell each of its chars came from (by byte offset).
        let mut text = String::with_capacity(chars.len());
        let mut cells: Vec<(usize, Point)> = Vec::with_capacity(chars.len());
        for (c, p) in chars {
            cells.push((text.len(), p));
            text.push(c);
        }
        // The point must be on a char that made it into the text (not a dropped blank).
        let at = cells.iter().find(|(_, p)| *p == self.point).map(|(b, _)| *b)?;

        for caps in TEXT_LINK.captures_iter(&text) {
            let m = caps.get(1)?;
            let raw = m.as_str().trim_end_matches(['.', ',', ';', ')', ']', '}', '>', '!', '?', '\'', '"']);
            let (from, to) = (m.start(), m.start() + raw.len());
            if raw.is_empty() || at < from || at >= to {
                continue;
            }
            let cells = cells.iter().filter(|(b, _)| (from..to).contains(b)).map(|(_, p)| *p).collect();
            return Some(Found { raw: raw.to_owned(), cells });
        }
        None
    }
}

fn path_len(l: &Link) -> usize {
    match &l.target {
        Target::File(p) => p.as_os_str().len(),
        Target::Url(u) => u.len(),
    }
}

fn is_windows_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
}

/// What a link's text or OSC 8 URI points at.
pub fn target(raw: &str) -> Option<Target> {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(Target::Url(raw.to_owned()));
    }
    let path = if let Some(rest) = raw.strip_prefix("file://") {
        // file://host/path: the host (usually empty or localhost) is dropped.
        let path = &rest[rest.find('/')?..];
        let decoded = percent_decode(path);
        #[cfg(windows)]
        let decoded = if decoded.starts_with('/') && is_windows_drive_path(&decoded[1..]) { decoded[1..].to_owned() } else { decoded };
        PathBuf::from(decoded)
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        std::env::home_dir()?.join(rest)
    } else if raw.starts_with('/') || is_windows_drive_path(raw) {
        PathBuf::from(raw)
    } else {
        return None;
    };
    Some(Target::File(path))
}

/// A relative path: a link only when that file or folder exists under one of
/// `bases` (most words aren't paths).
fn relative(raw: &str, bases: &Bases) -> Option<Target> {
    if !may_be_relative(raw) {
        return None;
    }
    let raw = raw.strip_prefix("./").or_else(|| raw.strip_prefix(".\\")).unwrap_or(raw);
    bases.iter().map(|b| b.join(raw)).find(|p| p.exists()).map(Target::File)
}

/// A bare word ("src", "and") isn't taken for a path: a folder, an extension
/// or a leading dot (`.env`) must show; dots alone ("...") aren't one.
fn may_be_relative(raw: &str) -> bool {
    let raw = raw.strip_prefix("./").or_else(|| raw.strip_prefix(".\\")).unwrap_or(raw);
    !raw.contains("://") && raw.contains(['/', '\\', '.']) && !raw.chars().all(|c| c == '.')
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn term(cols: usize, output: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(cols, 6), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output.as_bytes());
        term
    }

    fn at(line: i32, col: usize) -> Point {
        Point::new(Line(line), Column(col))
    }

    #[test]
    fn osc8_hyperlink_gives_its_uri_not_the_shown_text() {
        let t = term(40, "see \x1b]8;;file:///tmp/a%20b/shot.png\x1b\\shot (75KB)\x1b]8;;\x1b\\ done");
        let link = link_at(&t, at(0, 6), &[]).expect("link");
        assert_eq!(link.target, Target::File("/tmp/a b/shot.png".into()));
        assert_eq!((link.start, link.end), (at(0, 4), at(0, 14)));
        assert_eq!(link_at(&t, at(0, 1), &[]), None);
    }

    #[test]
    fn plain_paths_and_urls_in_text() {
        let t = term(60, "open /tmp/x/shot.png, then https://example.com/a?b=1.");
        assert_eq!(link_at(&t, at(0, 8), &[]).unwrap().target, Target::File("/tmp/x/shot.png".into()));
        assert_eq!(link_at(&t, at(0, 30), &[]).unwrap().target, Target::Url("https://example.com/a?b=1".into()));
        assert_eq!(link_at(&t, at(0, 2), &[]), None);
    }

    #[test]
    fn a_path_is_read_across_a_soft_wrap() {
        let t = term(12, "$ /private/tmp/claude/shot.png");
        let link = link_at(&t, at(2, 1), &[]).expect("link on the wrapped row");
        assert_eq!(link.target, Target::File("/private/tmp/claude/shot.png".into()));
        assert_eq!(link.start, at(0, 2));
    }

    #[test]
    fn a_line_number_suffix_is_not_part_of_the_path() {
        let t = term(60, r"src/x at /repo/src/main.rs:12:3 and C:\repo\src\main.rs:12:3");
        assert_eq!(link_at(&t, at(0, 12), &[]).unwrap().target, Target::File("/repo/src/main.rs".into()));
        assert_eq!(link_at(&t, at(0, 42), &[]).unwrap().target, Target::File(r"C:\repo\src\main.rs".into()));
    }

    #[test]
    fn a_path_the_program_broke_onto_an_indented_row_is_joined_when_it_exists() {
        // As Claude Code prints it: its own newline, then an indent.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let file = dir.join("b94b13dd-6d5c-4fb4-bb80-270e4c9b2443").join("run1.txt");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        let shown = file.to_string_lossy().into_owned();
        let (head, tail) = shown.split_at(shown.find("-bb80").unwrap());
        let t = term(120, &format!("  Log: {head}\r\n  {tail}.\r\n  Next: you"));
        for click in [at(0, 9), at(1, 4)] {
            let link = link_at(&t, click, &[]).expect("link on either row");
            assert_eq!(link.target, Target::File(file.clone()), "clicked {click:?}");
            assert_eq!((link.start, link.end), (at(0, 7), at(1, 2 + tail.len() - 1)));
            // Underlined: the two parts, not the blanks after the first or the indent.
            assert_eq!(link.rows, [(Line(0), Column(7), Column(6 + head.len())), (Line(1), Column(2), Column(1 + tail.len()))]);
            assert!(!link.covers(at(0, 7 + head.len())) && !link.covers(at(1, 0)));
        }
        // A path that doesn't exist is not glued to the next row's words.
        let t = term(60, "  see /tmp/no-such-dir-sg\r\n  readme");
        assert_eq!(link_at(&t, at(0, 8), &[]).unwrap().target, Target::File("/tmp/no-such-dir-sg".into()));
    }

    #[test]
    fn a_relative_path_opens_under_the_folder_or_its_repo_root() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().to_path_buf();
        let sub = repo.join("packages/designer");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("docs/architecture")).unwrap();
        std::fs::create_dir_all(sub.join("src")).unwrap();
        std::fs::write(repo.join("docs/architecture/06-decisions.md"), b"x").unwrap();
        std::fs::write(sub.join("src/main.ts"), b"x").unwrap();
        std::fs::write(repo.join("Cargo.toml"), b"x").unwrap();
        let bases = bases(Some(sub.to_str().unwrap()));
        assert_eq!(bases, [sub.clone(), repo.clone()]);

        let t = term(80, "- docs/architecture/06-decisions.md: both added an ADR\r\nsee ./src/main.ts:12, Cargo.toml");
        let link = link_at(&t, at(0, 5), &bases).expect("repo-relative");
        assert_eq!(link.target, Target::File(repo.join("docs/architecture/06-decisions.md")));
        assert_eq!((link.start, link.end), (at(0, 2), at(0, 34)));
        assert_eq!(link_at(&t, at(1, 8), &bases).unwrap().target, Target::File(sub.join("src/main.ts")));
        assert_eq!(link_at(&t, at(1, 25), &bases).unwrap().target, Target::File(repo.join("Cargo.toml")));
        // Words, and paths that aren't there, stay text.
        assert_eq!(link_at(&t, at(0, 40), &bases), None);
        let t = term(80, "src or docs/missing.md");
        assert_eq!(link_at(&t, at(0, 1), &bases), None);
        assert_eq!(link_at(&t, at(0, 10), &bases), None);
        assert_eq!(link_at(&t, at(0, 1), &[]), None);
    }

    #[test]
    fn a_folder_on_one_row_gives_way_to_the_file_the_next_row_completes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let file = dir.join("src").join("main.rs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        let shown = file.to_string_lossy().into_owned();
        let (head, tail) = shown.split_at(shown.rfind(['/', '\\']).unwrap());
        let t = term(120, &format!("  Out: {head}\r\n  {tail}"));
        for click in [at(0, 9), at(1, 3)] {
            assert_eq!(link_at(&t, click, &[]).unwrap().target, Target::File(file.clone()), "clicked {click:?}");
        }
    }

    #[test]
    fn commas_wide_chars_and_blanks() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for f in ["src/a.rs", "src/b.rs", "日本.md"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let bases = [dir.clone()];
        let t = term(60, "src/a.rs,src/b.rs  日本.md");
        assert_eq!(link_at(&t, at(0, 1), &bases).unwrap().target, Target::File(dir.join("src/a.rs")));
        assert_eq!(link_at(&t, at(0, 10), &bases).unwrap().target, Target::File(dir.join("src/b.rs")));
        // Either half of a wide char.
        assert_eq!(link_at(&t, at(0, 19), &bases).unwrap().target, Target::File(dir.join("日本.md")));
        assert_eq!(link_at(&t, at(0, 20), &bases).unwrap().target, Target::File(dir.join("日本.md")));
        assert_eq!(link_at(&t, at(0, 18), &bases), None);
    }

    #[test]
    fn dotfiles_are_paths_and_dots_are_not() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(".env"), b"x").unwrap();
        let bases = [tmp.path().to_path_buf()];
        let t = term(40, "edit .env then ... done");
        assert_eq!(link_at(&t, at(0, 6), &bases).unwrap().target, Target::File(tmp.path().join(".env")));
        assert_eq!(link_at(&t, at(0, 15), &bases), None);
    }

    #[test]
    fn a_click_on_text_that_reads_as_a_path_is_the_links_before_the_disk_answers() {
        let t = term(40, "see src/main.rs and words");
        assert!(snapshot(&t, at(0, 5)).unwrap().has_candidate());
        assert!(!snapshot(&t, at(0, 17)).unwrap().has_candidate(), "a word without / or .");
        assert!(snapshot(&t, at(0, 3)).is_none(), "a blank");
    }

}
