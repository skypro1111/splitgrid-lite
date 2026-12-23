//! Client-side sort: a stable, numeric-aware order of the rows by one column, as a display → model
//! permutation. Keys are computed once per sort, not in the comparator.

use std::cmp::Ordering;

use sql_core::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Asc,
    Desc,
}

/// The column the rows are sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortBy {
    pub col: usize,
    pub dir: Dir,
}

/// A header click's next state: none → ascending → descending → none.
pub fn cycle(current: Option<SortBy>, col: usize) -> Option<SortBy> {
    match current {
        Some(SortBy { col: c, dir: Dir::Asc }) if c == col => Some(SortBy { col, dir: Dir::Desc }),
        Some(SortBy { col: c, dir: Dir::Desc }) if c == col => None,
        _ => Some(SortBy { col, dir: Dir::Asc }),
    }
}

/// What a cell sorts by. NULL (and a new row's DEFAULT) sorts after every value ascending, as
/// Postgres orders NULLs; numbers before text; text in natural order.
#[derive(Debug, PartialEq)]
pub enum Key {
    Num(f64),
    Text(String),
    Null,
}

impl Key {
    pub fn of(v: Option<&Value>) -> Key {
        match v {
            None | Some(Value::Null) => Key::Null,
            Some(Value::Int(i)) => Key::Num(*i as f64),
            Some(Value::Float(f)) if f.is_nan() => Key::Null,
            Some(Value::Float(f)) => Key::Num(*f),
            Some(Value::Bool(b)) => Key::Num(*b as u8 as f64),
            Some(Value::Decimal(s) | Value::Text(s) | Value::Other(s)) => match s.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => Key::Num(n),
                _ => Key::Text(s.clone()),
            },
            Some(Value::Uuid(s) | Value::Date(s) | Value::Time(s) | Value::Timestamp(s)) => Key::Text(s.clone()),
            Some(v) => Key::Text(v.display()),
        }
    }
}

pub fn compare(a: &Key, b: &Key) -> Ordering {
    match (a, b) {
        (Key::Null, Key::Null) => Ordering::Equal,
        (Key::Null, _) => Ordering::Greater,
        (_, Key::Null) => Ordering::Less,
        (Key::Num(x), Key::Num(y)) => x.total_cmp(y),
        (Key::Num(_), Key::Text(_)) => Ordering::Less,
        (Key::Text(_), Key::Num(_)) => Ordering::Greater,
        (Key::Text(x), Key::Text(y)) => natural(x, y),
    }
}

/// Natural order: digit runs compare by value ("a2" < "a10"), letters case-insensitively, with the
/// plain byte order as the last tie-break so the order is total.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (run(&mut x), run(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(p), Some(q)) => {
                let o = p.to_lowercase().cmp(q.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The display order of the first `sorted` rows by `keys` (one per row), stable; rows past
/// `keys.len()` (new rows) keep their place at the bottom. `total` is the row count.
pub fn order(keys: &[Key], dir: Dir, total: usize) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..keys.len()).collect();
    idx.sort_by(|&a, &b| {
        let o = compare(&keys[a], &keys[b]);
        if dir == Dir::Desc { o.reverse() } else { o }
    });
    idx.extend(keys.len()..total);
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn header_clicks_cycle() {
        let a = cycle(None, 2);
        assert_eq!(a, Some(SortBy { col: 2, dir: Dir::Asc }));
        let d = cycle(a, 2);
        assert_eq!(d, Some(SortBy { col: 2, dir: Dir::Desc }));
        assert_eq!(cycle(d, 2), None);
        assert_eq!(cycle(d, 0), Some(SortBy { col: 0, dir: Dir::Asc }), "another column starts over");
    }

    #[test]
    fn numbers_sort_by_value_even_as_text() {
        let vals = [t("10"), Value::Int(9), Value::Decimal("9.5".into()), t("100"), Value::Float(-1.)];
        let keys: Vec<Key> = vals.iter().map(|v| Key::of(Some(v))).collect();
        assert_eq!(order(&keys, Dir::Asc, keys.len()), vec![4, 1, 2, 0, 3]);
    }

    #[test]
    fn natural_text_order() {
        assert_eq!(natural("item2", "item10"), Ordering::Less);
        assert_eq!(natural("Apple", "banana"), Ordering::Less);
        assert_eq!(natural("a007", "a7"), Ordering::Less, "equal by value: byte order breaks the tie");
        assert_eq!(natural("x", "x1"), Ordering::Less);
        assert_eq!(natural("", ""), Ordering::Equal);
    }

    #[test]
    fn nulls_go_last_ascending_and_first_descending() {
        let keys = vec![Key::Null, Key::Num(2.), Key::Text("a".into()), Key::Num(1.)];
        assert_eq!(order(&keys, Dir::Asc, 4), vec![3, 1, 2, 0]);
        assert_eq!(order(&keys, Dir::Desc, 4), vec![0, 2, 1, 3]);
    }

    #[test]
    fn stable_in_both_directions_and_new_rows_stay_last() {
        let keys = vec![Key::Num(1.), Key::Num(0.), Key::Num(1.), Key::Num(0.)];
        assert_eq!(order(&keys, Dir::Asc, 6), vec![1, 3, 0, 2, 4, 5]);
        assert_eq!(order(&keys, Dir::Desc, 6), vec![0, 2, 1, 3, 4, 5]);
    }

    #[test]
    fn keys_of_values() {
        assert_eq!(Key::of(None), Key::Null);
        assert_eq!(Key::of(Some(&Value::Null)), Key::Null);
        assert_eq!(Key::of(Some(&Value::Bool(true))), Key::Num(1.));
        assert_eq!(Key::of(Some(&t(" 3 "))), Key::Num(3.));
        assert_eq!(Key::of(Some(&t("nan"))), Key::Text("nan".into()));
        assert_eq!(Key::of(Some(&Value::Date("2024-01-02".into()))), Key::Text("2024-01-02".into()));
    }
}
