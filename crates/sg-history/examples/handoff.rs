//! Try the Antigravity → Claude Code hand-over on a transcript, outside Lite:
//! `cargo run -p sg-history --example handoff -- <transcript.jsonl> <out dir> [--summarize]`.
//! Writes `transcript.md` (every turn in full), `input.md` (what the model gets) and, with `--summarize`,
//! `handoff.md`; prints only their sizes.

use sg_history::handoff::{SUMMARY_INPUT_CHARS, agy_turns, condense, summarize};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(transcript), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: handoff <transcript.jsonl> <out dir> [--summarize]");
        std::process::exit(2);
    };
    let out = std::path::Path::new(out);
    std::fs::create_dir_all(out).unwrap();
    let turns = agy_turns(&std::fs::read(transcript).unwrap());
    let full = condense("# Antigravity conversation\n", &turns, None);
    let input = condense("# Antigravity conversation\n", &turns, Some(SUMMARY_INPUT_CHARS));
    std::fs::write(out.join("transcript.md"), &full).unwrap();
    std::fs::write(out.join("input.md"), &input).unwrap();
    println!("turns {}, full {} chars, input {} chars", turns.len(), full.chars().count(), input.chars().count());
    if args.iter().any(|a| a == "--summarize") {
        let exe = sg_history::distill::resolve_claude_executable(None).expect("claude not found");
        let started = std::time::Instant::now();
        match summarize(exe, out, &input, &sg_history::CancelToken::new()) {
            Ok(doc) => {
                std::fs::write(out.join("handoff.md"), &doc).unwrap();
                println!("handoff {} chars in {:.0?}", doc.chars().count(), started.elapsed());
            }
            Err(e) => println!("failed after {:.0?}: {e}", started.elapsed()),
        }
    }
}
