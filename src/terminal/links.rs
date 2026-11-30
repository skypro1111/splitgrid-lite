//! Links in the terminal that ⌘-click opens: OSC 8 hyperlinks (CLIs print file
//! paths and URLs as these; Settings → Terminal can ask them to, see
//! `add_hyperlink_env`), else URLs and absolute paths in the text itself,
//! read across soft-wrapped rows (Electron's OSC8LinkProvider + UrlRegexProvider).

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
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    File(PathBuf),
}

/// The link at `point` (a grid point: scrollback lines are negative), if any.
pub fn link_at<T: EventListener>(term: &Term<T>, point: Point) -> Option<Link> {
    hyperlink_at(term, point).or_else(|| text_link_at(term, point))
}

/// The OSC 8 hyperlink on the cell at `point`, spread over the neighbouring
/// cells (wrapped rows included) that carry the same one.
fn hyperlink_at<T: EventListener>(term: &Term<T>, point: Point) -> Option<Link> {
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
    Some(Link { target, start, end })
}

/// URLs, and absolute or ~ paths, at the start of the text or after a space,
/// quote or bracket. A path stops at a `:` so `file.rs:12:3` opens file.rs.
static TEXT_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[\s'"`(\[<{=])((?:https?|file)://[^\s<>"'`]+|~?/[^\s<>"'`:|]+)"#).expect("link regex")
});

/// How many rows either side a path broken by the program itself is looked for.
const HARD_WRAP_ROWS: i32 = 2;

/// A URL or path under `point`: in the logical line (the rows the terminal
/// soft-wrapped), or, for a path, across rows the program broke itself.
/// Claude Code wraps its own output, so a long path arrives as two rows, the
/// second indented: rows around the click are joined at such breaks without
/// the blanks there, and the result counts only when that file exists.
fn text_link_at<T: EventListener>(term: &Term<T>, point: Point) -> Option<Link> {
    let grid = term.grid();
    let (top, bottom, cols) = (Line(-(grid.history_size() as i32)), Line(grid.screen_lines() as i32 - 1), grid.columns());
    let wraps = |line: Line| grid[line][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let mut first = point.line;
    while first > top && wraps(first - 1) {
        first -= 1;
    }
    let mut last = point.line;
    while last < bottom && wraps(last) {
        last += 1;
    }
    let base = link_in_rows(term, first, last, point);
    let exists = |l: &Link| matches!(&l.target, Target::File(p) if p.exists());
    if base.as_ref().is_none_or(|l| matches!(l.target, Target::File(_)) && !exists(l)) {
        let mut best: Option<Link> = None;
        for up in 0..=HARD_WRAP_ROWS {
            for down in 0..=HARD_WRAP_ROWS {
                let (from, to) = (Line((first.0 - up).max(top.0)), Line((last.0 + down).min(bottom.0)));
                if (from, to) == (first, last) {
                    continue;
                }
                let longer = |l: &Link, b: &Link| path_len(l) > path_len(b);
                if let Some(l) = link_in_rows(term, from, to, point).filter(exists)
                    && best.as_ref().is_none_or(|b| longer(&l, b))
                {
                    best = Some(l);
                }
            }
        }
        if best.is_some() {
            return best;
        }
    }
    base
}

fn path_len(l: &Link) -> usize {
    match &l.target {
        Target::File(p) => p.as_os_str().len(),
        Target::Url(u) => u.len(),
    }
}

/// The link under `point` in rows `first..=last`, joined as one text: straight
/// on at a soft wrap, without the blanks around it at a hard break.
fn link_in_rows<T: EventListener>(term: &Term<T>, first: Line, last: Line, point: Point) -> Option<Link> {
    let grid = term.grid();
    let cols = grid.columns();
    let mut chars: Vec<(char, Point)> = Vec::new();
    let mut line = first;
    loop {
        let row: Vec<(char, Point)> = (0..cols)
            .filter(|col| !grid[line][Column(*col)].flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER))
            .map(|col| {
                let c = grid[line][Column(col)].c;
                (if c == '\0' { ' ' } else { c }, Point::new(line, Column(col)))
            })
            .collect();
        let prev: Line = line - 1;
        let hard_break_before = line > first && !grid[prev][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        if hard_break_before {
            while chars.last().is_some_and(|(c, _)| *c == ' ') {
                chars.pop();
            }
            chars.extend(row.into_iter().skip_while(|(c, _)| *c == ' '));
        } else {
            chars.extend(row);
        }
        if line == last {
            break;
        }
        line += 1;
    }

    // The text, and the cell each of its chars came from (by byte offset).
    let mut text = String::with_capacity(chars.len());
    let mut cells: Vec<(usize, Point)> = Vec::with_capacity(chars.len());
    for (c, p) in chars {
        cells.push((text.len(), p));
        text.push(c);
    }
    // The click must be on a char that made it into the text (not a dropped blank).
    let at = cells.iter().find(|(_, p)| *p == point).map(|(b, _)| *b)?;

    for caps in TEXT_LINK.captures_iter(&text) {
        let m = caps.get(1)?;
        let raw = m.as_str().trim_end_matches(['.', ',', ';', ')', ']', '}', '>', '!', '?', '\'', '"']);
        let (from, to) = (m.start(), m.start() + raw.len());
        if raw.is_empty() || at < from || at >= to {
            continue;
        }
        let cell_of = |byte: usize| cells.iter().take_while(|(b, _)| *b <= byte).last().map(|(_, p)| *p);
        let target = target(raw)?;
        return Some(Link { target, start: cell_of(from)?, end: cell_of(to - 1)? });
    }
    None
}

/// What a link's text or OSC 8 URI points at.
pub fn target(raw: &str) -> Option<Target> {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(Target::Url(raw.to_owned()));
    }
    let path = if let Some(rest) = raw.strip_prefix("file://") {
        // file://host/path: the host (usually empty or localhost) is dropped.
        let path = &rest[rest.find('/')?..];
        PathBuf::from(percent_decode(path))
    } else if let Some(rest) = raw.strip_prefix("~/") {
        std::env::home_dir()?.join(rest)
    } else if raw.starts_with('/') {
        PathBuf::from(raw)
    } else {
        return None;
    };
    Some(Target::File(path))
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
        let link = link_at(&t, at(0, 6)).expect("link");
        assert_eq!(link.target, Target::File("/tmp/a b/shot.png".into()));
        assert_eq!((link.start, link.end), (at(0, 4), at(0, 14)));
        assert_eq!(link_at(&t, at(0, 1)), None);
    }

    #[test]
    fn plain_paths_and_urls_in_text() {
        let t = term(60, "open /tmp/x/shot.png, then https://example.com/a?b=1.");
        assert_eq!(link_at(&t, at(0, 8)).unwrap().target, Target::File("/tmp/x/shot.png".into()));
        assert_eq!(link_at(&t, at(0, 30)).unwrap().target, Target::Url("https://example.com/a?b=1".into()));
        assert_eq!(link_at(&t, at(0, 2)), None);
    }

    #[test]
    fn a_path_is_read_across_a_soft_wrap() {
        let t = term(12, "$ /private/tmp/claude/shot.png");
        let link = link_at(&t, at(2, 1)).expect("link on the wrapped row");
        assert_eq!(link.target, Target::File("/private/tmp/claude/shot.png".into()));
        assert_eq!(link.start, at(0, 2));
    }

    #[test]
    fn a_line_number_suffix_is_not_part_of_the_path() {
        let t = term(40, "src/x at /repo/src/main.rs:12:3");
        assert_eq!(link_at(&t, at(0, 12)).unwrap().target, Target::File("/repo/src/main.rs".into()));
    }

    #[test]
    fn a_path_the_program_broke_onto_an_indented_row_is_joined_when_it_exists() {
        // As Claude Code prints it: its own newline, then an indent.
        let dir = std::env::temp_dir().join(format!("sg-links-{}", std::process::id()));
        let file = dir.join("b94b13dd-6d5c-4fb4-bb80-270e4c9b2443").join("run1.txt");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        let shown = file.to_string_lossy().into_owned();
        let (head, tail) = shown.split_at(shown.find("-bb80").unwrap());
        let t = term(120, &format!("  Log: {head}\r\n  {tail}.\r\n  Next: you"));
        for click in [at(0, 9), at(1, 4)] {
            let link = link_at(&t, click).expect("link on either row");
            assert_eq!(link.target, Target::File(file.clone()), "clicked {click:?}");
            assert_eq!((link.start, link.end), (at(0, 7), at(1, 2 + tail.len() - 1)));
        }
        // A path that doesn't exist is not glued to the next row's words.
        let t = term(60, "  see /tmp/no-such-dir-sg\r\n  readme");
        assert_eq!(link_at(&t, at(0, 8)).unwrap().target, Target::File("/tmp/no-such-dir-sg".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
