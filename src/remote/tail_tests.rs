// Transcript tails: offsets, torn lines, rewrites, the backlog and the path gate. A tempdir stands in for $HOME.

use std::io::Write as _;

use serde_json::json;

use super::*;

fn user(uuid: &str, text: &str) -> String {
    json!({ "type": "user", "uuid": uuid, "message": { "content": text } }).to_string() + "\n"
}

fn reply(uuid: &str, text: &str) -> String {
    json!({ "type": "assistant", "uuid": uuid, "message": { "model": "m", "content": [{ "type": "thinking", "thinking": "hmm" }, { "type": "text", "text": text }] } }).to_string()
        + "\n"
}

fn append(path: &Path, s: &str) {
    std::fs::OpenOptions::new().append(true).create(true).open(path).unwrap().write_all(s.as_bytes()).unwrap();
}

#[test]
fn reads_from_the_remembered_offset_and_waits_for_whole_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s1.jsonl");
    append(&path, &user("u1", "Fix the reconnect loop"));
    let mut tail = Tail::new("s1", "claude", path.clone());

    let (reset, items) = tail.read().unwrap().unwrap();
    assert!(reset, "the first read is the backlog");
    assert_eq!(items.len(), 1);
    assert_eq!((items[0]["id"].as_str(), items[0]["seq"].as_u64(), items[0]["kind"].as_str()), (Some("u1"), Some(0), Some("user")));
    assert_eq!((tail.title(), tail.first_prompt()), (None, Some("Fix the reconnect loop")));
    let after_first = tail.offset();
    assert_eq!(after_first, std::fs::metadata(&path).unwrap().len());
    assert!(tail.read().unwrap().is_none(), "nothing new");

    // Half a line: not consumed until it is whole.
    let line = reply("a1", "Done.");
    let (head, rest) = line.split_at(20);
    append(&path, head);
    assert!(tail.read().unwrap().is_none());
    assert_eq!(tail.offset(), after_first);
    append(&path, rest);
    let (reset, items) = tail.read().unwrap().unwrap();
    assert!(!reset);
    assert_eq!(items.len(), 1, "thinking is never an item");
    assert_eq!((items[0]["kind"].as_str(), items[0]["text"].as_str(), items[0]["seq"].as_u64()), (Some("assistant"), Some("Done."), Some(1000)));
    assert!(!items[0].to_string().contains("hmm"));

    // A repeated record (a resumed session writes some again) is not sent twice.
    append(&path, &user("u1", "Fix the reconnect loop"));
    assert!(tail.read().unwrap().is_none());
    assert_eq!(tail.backlog().len(), 2);
}

#[test]
fn a_shorter_file_is_read_again_with_reset_and_the_backlog_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s1.jsonl");
    let many: String = (0..BACKLOG + 20).map(|i| user(&format!("u{i}"), &format!("prompt number {i}"))).collect();
    append(&path, &many);
    let mut tail = Tail::new("s1", "claude", path.clone());
    let (_, items) = tail.read().unwrap().unwrap();
    assert_eq!(items.len(), BACKLOG, "the last 300 only");
    assert_eq!(items[0]["id"], "u20");

    std::fs::write(&path, user("x1", "a new start")).unwrap();
    let (reset, items) = tail.read().unwrap().unwrap();
    assert!(reset);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "x1");
}

#[test]
fn antigravity_steps_get_session_scoped_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript_full.jsonl");
    let step = |i: i64, kind: &str, content: &str| json!({ "step_index": i, "type": kind, "content": content }).to_string() + "\n";
    append(&path, &(step(0, "USER_INPUT", "<USER_REQUEST>hi</USER_REQUEST>") + &step(1, "PLANNER_RESPONSE", "Hello.")));
    let mut tail = Tail::new("conv-1", "antigravity", path);
    let (_, items) = tail.read().unwrap().unwrap();
    let ids: Vec<&str> = items.iter().filter_map(|i| i["id"].as_str()).collect();
    assert_eq!(ids, ["conv-1:s0", "conv-1:s1"]);
}

#[test]
fn only_transcripts_under_the_agents_folders_are_read() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let claude = h.join(".claude/projects/-w");
    let gemini = h.join(".gemini/antigravity-cli/brain/c1");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::create_dir_all(&gemini).unwrap();
    let ok1 = claude.join("s1.jsonl");
    let ok2 = gemini.join("transcript_full.jsonl");
    let not_jsonl = claude.join("notes.txt");
    let outside = h.join("s1.jsonl");
    for p in [&ok1, &ok2, &not_jsonl, &outside] {
        std::fs::write(p, "{}\n").unwrap();
    }
    assert!(allowed_transcript(&ok1, h).is_some());
    assert!(allowed_transcript(&ok2, h).is_some());
    assert!(allowed_transcript(&not_jsonl, h).is_none());
    assert!(allowed_transcript(&outside, h).is_none());
    assert!(allowed_transcript(&claude.join("../../../s1.jsonl"), h).is_none(), "no way out through ..");
    // A link inside ~/.claude to a file outside it.
    #[cfg(unix)]
    {
        let link = claude.join("link.jsonl");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(allowed_transcript(&link, h).is_none());
    }
    assert!(allowed_transcript(&claude.join("missing.jsonl"), h).is_none());
}

#[test]
fn note_titles_are_unescaped() {
    use super::note_title;
    assert_eq!(note_title("title:\"train_liltts\" last_user_view_time:{seconds:1}").as_deref(), Some("train_liltts"));
    assert_eq!(note_title("other:1\ntitle: \"a \\\"b\\\" c\"").as_deref(), Some("a \"b\" c"));
    assert_eq!(note_title("title:\"\\320\\237\\321\\200\\320\\270\\320\\262\\321\\226\\321\\202\"").as_deref(), Some("Привіт"));
    assert_eq!(note_title("title:\"Привіт\"").as_deref(), Some("Привіт"));
    assert_eq!(note_title("title:\"  \""), None);
    assert_eq!(note_title("marked_as_unread:false"), None);
    assert_eq!(note_title("title:\"unterminated"), None);
}

#[test]
fn extra_sibling_xdg_and_symlinked_projects_roots_are_allowed() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();

    // Auto-discovered multi-account sibling (`~/.claude-work/projects/...`)
    let sibling = h.join(".claude-work/projects/-repo");
    std::fs::create_dir_all(&sibling).unwrap();
    let sib_file = sibling.join("s2.jsonl");
    std::fs::write(&sib_file, "{}\n").unwrap();
    assert!(allowed_transcript(&sib_file, h).is_some());

    // Auto-discovered XDG `~/.config/claude/projects/...`
    let xdg = h.join(".config/claude/projects/-repo");
    std::fs::create_dir_all(&xdg).unwrap();
    let xdg_file = xdg.join("s3.jsonl");
    std::fs::write(&xdg_file, "{}\n").unwrap();
    assert!(allowed_transcript(&xdg_file, h).is_some());

    // Arbitrary user-configured extra folder outside standard roots
    let custom_base = tempfile::tempdir().unwrap();
    let custom_file = custom_base.path().join("projects/-repo/s4.jsonl");
    std::fs::create_dir_all(custom_file.parent().unwrap()).unwrap();
    std::fs::write(&custom_file, "{}\n").unwrap();
    assert!(allowed_transcript(&custom_file, h).is_none());
    let extra = vec![custom_base.path().to_string_lossy().into_owned()];
    assert!(allowed_transcript_with_extra(&custom_file, h, &extra).is_some());

    // Symlinked `~/.claude/projects` pointing to another directory
    #[cfg(unix)]
    {
        let linked_target = tempfile::tempdir().unwrap();
        let proj_dir = linked_target.path().join("-app");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let linked_file = proj_dir.join("s5.jsonl");
        std::fs::write(&linked_file, "{}\n").unwrap();
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        std::os::unix::fs::symlink(linked_target.path(), h.join(".claude/projects")).unwrap();
        assert!(allowed_transcript(&h.join(".claude/projects/-app/s5.jsonl"), h).is_some());
    }
}
