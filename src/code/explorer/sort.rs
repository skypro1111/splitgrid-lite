//! Natural order for the explorer: `file2` before `file10`, case-insensitive, folders first. A small comparator of
//! our own (no ICU collator): digit runs compare as numbers, everything else char by char in lower case; names
//! that still tie (`a1` and `a01`, `A` and `a`) are put in a fixed order, the shorter first, then by bytes.

use std::cmp::Ordering;
use std::iter::Peekable;
use std::str::Chars;

/// Natural, case-insensitive order of two names; never `Equal` for different names.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    natural(a, b).then_with(|| a.len().cmp(&b.len())).then_with(|| a.cmp(b))
}

/// Folders before files, then [`compare_names`].
pub fn compare_entries(a_dir: bool, a: &str, b_dir: bool, b: &str) -> Ordering {
    b_dir.cmp(&a_dir).then_with(|| compare_names(a, b))
}

fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (m, n) = (digits(&mut x), digits(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                // Same digits without leading zeros: by length first, then digit by digit.
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn digits(it: &mut Peekable<Chars>) -> String {
    let mut s = String::new();
    while let Some(c) = it.next_if(char::is_ascii_digit) {
        s.push(c);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        v.sort_by(|a, b| compare_names(a, b));
        v
    }

    #[test]
    fn numbers_compare_as_numbers() {
        assert_eq!(sorted(&["file10.txt", "file2.txt", "file1.txt", "file20.txt"]), ["file1.txt", "file2.txt", "file10.txt", "file20.txt"]);
        assert_eq!(sorted(&["v1.10", "v1.9", "v1.2"]), ["v1.2", "v1.9", "v1.10"]);
        // Longer than any integer type.
        assert_eq!(compare_names("x123456789012345678901234567890", "x99"), Ordering::Greater);
    }

    #[test]
    fn case_insensitive_with_a_fixed_order_for_ties() {
        assert_eq!(sorted(&["b.txt", "B.txt", "a.txt", "C.txt"]), ["a.txt", "B.txt", "b.txt", "C.txt"]);
        assert_eq!(sorted(&["a01", "a1", "a001"]), ["a1", "a01", "a001"]);
        assert_eq!(compare_names("Readme", "README").reverse(), compare_names("README", "Readme"));
        assert_ne!(compare_names("a1", "a01"), Ordering::Equal);
        assert_eq!(compare_names("same", "same"), Ordering::Equal);
    }

    #[test]
    fn folders_first() {
        let mut v = [(false, "a.txt"), (true, "z"), (false, "B"), (true, "src10"), (true, "src9")];
        v.sort_by(|a, b| compare_entries(a.0, a.1, b.0, b.1));
        let names: Vec<&str> = v.iter().map(|e| e.1).collect();
        assert_eq!(names, ["src9", "src10", "z", "a.txt", "B"]);
    }

    #[test]
    fn non_ascii_names() {
        assert_eq!(sorted(&["Яблуко", "абетка", "Бук"]), ["абетка", "Бук", "Яблуко"]);
    }
}
