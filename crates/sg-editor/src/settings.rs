//! Editor settings and indentation detection.

use ropey::Rope;

use crate::buffer::{LF, slice_str};

/// What the editing commands need to know about the file and the user's preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Columns per tab stop (and per indent level).
    pub tab_size: usize,
    /// Indent with spaces (true) or tabs.
    pub insert_spaces: bool,
    /// The highlighter language name (`rust`, `python`, …; see `src/ide/files.rs` `language()`).
    pub language: String,
    /// Insert the closing char of a pair when typing its opening one.
    pub auto_close: bool,
    /// Wrap a non-empty selection in a pair when typing its opening char.
    pub auto_surround: bool,
    /// The pairs auto-closing, overtyping and surrounding know.
    pub pairs: Vec<(char, char)>,
    /// Indent after a line ending in `:` (Python and other off-side languages).
    pub indent_after_colon: bool,
}

/// The pairs every language gets.
pub const DEFAULT_PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')];

impl Default for Settings {
    fn default() -> Self {
        Settings::for_language("text")
    }
}

impl Settings {
    /// Defaults for a language: 4 spaces, every pair (Rust leaves `'` alone for lifetimes), `:` indents in Python.
    pub fn for_language(language: &str) -> Settings {
        let pairs = DEFAULT_PAIRS.iter().copied().filter(|&(o, _)| !(o == '\'' && language == "rust")).collect();
        Settings {
            tab_size: 4,
            insert_spaces: true,
            language: language.to_owned(),
            auto_close: true,
            auto_surround: true,
            pairs,
            indent_after_colon: language == "python",
        }
    }

    /// One indent level: `tab_size` spaces or a tab.
    pub fn indent_unit(&self) -> String {
        if self.insert_spaces { " ".repeat(self.tab_size.max(1)) } else { "\t".to_owned() }
    }

    /// The closing char of an opening one.
    pub fn closing_of(&self, open: char) -> Option<char> {
        self.pairs.iter().find(|p| p.0 == open).map(|p| p.1)
    }

    /// The opening char of a closing one.
    pub fn opening_of(&self, close: char) -> Option<char> {
        self.pairs.iter().find(|p| p.1 == close).map(|p| p.0)
    }

    /// Applies a detected indentation.
    pub fn with_indentation(mut self, ind: Indentation) -> Settings {
        self.insert_spaces = ind.insert_spaces;
        if let Some(t) = ind.tab_size {
            self.tab_size = t;
        }
        self
    }
}

/// How a file is indented, as far as [`detect_indentation`] can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indentation {
    pub insert_spaces: bool,
    /// The space step, when spaces are used and a step stands out.
    pub tab_size: Option<usize>,
}

/// Lines [`detect_indentation`] looks at, at most.
pub const DETECT_SAMPLE_LINES: usize = 10_000;

/// Guesses tabs vs spaces and the space step from the first [`DETECT_SAMPLE_LINES`] lines (each read only up
/// to its first non-whitespace char). `None` when no line is indented.
pub fn detect_indentation(rope: &Rope) -> Option<Indentation> {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    let mut deltas = [0usize; 9];
    let mut prev_spaces: Option<usize> = None;
    let mut lines = rope.lines(LF);
    let mut n = 0;
    while let Some(line) = lines.next() {
        n += 1;
        if n > DETECT_SAMPLE_LINES {
            break;
        }
        let mut lead = 0usize;
        let mut first = None;
        let mut blank = true;
        for c in line.chars() {
            match c {
                ' ' | '\t' => {
                    first.get_or_insert(c);
                    lead += 1;
                }
                '\n' | '\r' => break,
                _ => {
                    blank = false;
                    break;
                }
            }
        }
        if blank {
            continue;
        }
        match first {
            Some('\t') => {
                tabs += 1;
                prev_spaces = None;
            }
            Some(_) => {
                spaces += 1;
                let indent = slice_str(line.slice(..lead)).chars().take_while(|&c| c == ' ').count();
                if let Some(p) = prev_spaces {
                    let d = indent.abs_diff(p);
                    if (2..=8).contains(&d) {
                        deltas[d] += 1;
                    }
                }
                prev_spaces = Some(indent);
            }
            None => prev_spaces = Some(0),
        }
    }
    if tabs == 0 && spaces == 0 {
        return None;
    }
    if tabs > spaces {
        return Some(Indentation { insert_spaces: false, tab_size: None });
    }
    // The most common step; ties go to 4, then 2.
    let best = [4usize, 2, 8, 3, 6, 5, 7].into_iter().max_by_key(|&d| (deltas[d], d == 4, d == 2)).filter(|&d| deltas[d] > 0);
    Some(Indentation { insert_spaces: true, tab_size: best })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(text: &str) -> Option<Indentation> {
        detect_indentation(&Rope::from_str(text))
    }

    #[test]
    fn detects_spaces_and_their_step() {
        let two = "a\n  b\n    c\n  d\ne\n";
        assert_eq!(detect(two), Some(Indentation { insert_spaces: true, tab_size: Some(2) }));
        let four = "fn a() {\n    x;\n    if y {\n        z;\n    }\n}\n";
        assert_eq!(detect(four), Some(Indentation { insert_spaces: true, tab_size: Some(4) }));
    }

    #[test]
    fn detects_tabs_and_nothing() {
        assert_eq!(detect("a\n\tb\n\t\tc\n"), Some(Indentation { insert_spaces: false, tab_size: None }));
        assert_eq!(detect("a\nb\n\n   \n"), None, "blank lines don't count");
    }

    #[test]
    fn samples_only_the_head_of_the_file() {
        let mut text = "x\n".repeat(DETECT_SAMPLE_LINES);
        text.push_str("\tindented\n");
        assert_eq!(detect(&text), None);
    }

    #[test]
    fn language_defaults() {
        let rust = Settings::for_language("rust");
        assert_eq!(rust.closing_of('\''), None, "lifetimes");
        assert_eq!(rust.closing_of('('), Some(')'));
        assert!(!rust.indent_after_colon);
        assert!(Settings::for_language("python").indent_after_colon);
        assert_eq!(Settings::default().indent_unit(), "    ");
        let tabs = Settings::default().with_indentation(Indentation { insert_spaces: false, tab_size: None });
        assert_eq!(tabs.indent_unit(), "\t");
        assert_eq!(tabs.opening_of('}'), Some('{'));
    }
}
