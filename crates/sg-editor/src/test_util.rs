//! Test helpers: texts with selections marked inline. `|` is a caret; `‹` and `›` are a selection's anchor
//! and head (`a‹bc›` is a forward selection, `a›bc‹` a backward one). The first marker is primary unless a
//! `^` follows another marker.

use crate::buffer::Buffer;
use crate::selection::{Selection, Selections};
use crate::typing::Plan;

pub fn parse(marked: &str) -> (Buffer, Selections) {
    let mut text = String::new();
    let mut sels = Vec::new();
    let mut anchor: Option<usize> = None;
    let mut head: Option<usize> = None;
    let mut primary = 0;
    for c in marked.chars() {
        match c {
            '|' => sels.push(Selection::caret(text.len())),
            '‹' => anchor = Some(text.len()),
            '›' => head = Some(text.len()),
            '^' => primary = sels.len().saturating_sub(1),
            _ => {
                text.push(c);
                continue;
            }
        }
        if let (Some(a), Some(h)) = (anchor, head) {
            sels.push(Selection::new(a, h));
            anchor = None;
            head = None;
        }
    }
    (Buffer::new(&text), Selections::new(sels, primary))
}

pub fn render(buf: &Buffer, sels: &Selections) -> String {
    let text = buf.to_string();
    let mut marks: Vec<(usize, &str)> = Vec::new();
    for s in sels.iter() {
        if s.is_empty() {
            marks.push((s.head, "|"));
        } else {
            marks.push((s.anchor, "‹"));
            marks.push((s.head, "›"));
        }
    }
    marks.sort_by_key(|m| m.0);
    let mut out = String::new();
    let mut at = 0;
    for (o, m) in marks {
        out.push_str(&text[at..o]);
        out.push_str(m);
        at = o;
    }
    out.push_str(&text[at..]);
    out
}

/// Applies a plan and renders the result.
pub fn run(buf: &mut Buffer, plan: Plan) -> String {
    let sels = plan.selections();
    buf.apply(plan.batch.edits());
    render(buf, &sels)
}

/// Parses, runs `f`, applies its plan and renders.
pub fn check(marked: &str, f: impl FnOnce(&Buffer, &Selections) -> Plan) -> String {
    let (mut buf, sels) = parse(marked);
    let plan = f(&buf, &sels);
    run(&mut buf, plan)
}
