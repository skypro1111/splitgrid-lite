use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;

fn touch(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.canonicalize().unwrap()
}

#[test]
fn kinds_by_extension() {
    assert_eq!(kind_of(Path::new("/a/b.PNG")), Some("image"));
    assert_eq!(kind_of(Path::new("x.mov")), Some("video"));
    assert_eq!(kind_of(Path::new("x.m4a")), Some("audio"));
    assert_eq!(kind_of(Path::new("x.pdf")), Some("document"));
    for no in ["x.txt", "x.svg", "x.html", ".env", "id_rsa", "x.json", "x.md", "server.key"] {
        assert_eq!(kind_of(Path::new(no)), None, "{no}");
    }
}

#[test]
fn candidates_from_links_code_and_words() {
    let text = "Saved [the chart](/tmp/out/chart.png) and `/Users/me/My Drive/clip one.mp4`.\n\
                Also ./rel/voice.m4a, see (~/Desktop/report.pdf). Not https://x.com/a.png nor notes.txt";
    assert_eq!(
        candidates(text),
        ["/tmp/out/chart.png", "/Users/me/My Drive/clip one.mp4", "./rel/voice.m4a", "~/Desktop/report.pdf"]
    );
    assert_eq!(candidates("[a](<file:///x/a%20b.png>) and [b](file:///x/a%20b.png)"), ["file:///x/a%20b.png"]);
}

#[test]
fn attached_lines_are_whole_paths() {
    let text = "What is on these?\n\n[Attached: /Users/me/Library/Application Support/SplitGrid/remote-uploads/s1/20261217-101500-abc123.heic]\n\
                [Attached: /Users/me/Library/Application Support/SplitGrid/remote-uploads/s1/20261217-101501-def456.txt]";
    assert_eq!(candidates(text), ["/Users/me/Library/Application Support/SplitGrid/remote-uploads/s1/20261217-101500-abc123.heic"], "text stays out");
    // Mid-line, two on a line (a prompt whose newlines were lost), with words around them.
    let text = "see [Attached: /a b/x.png] and [Attached: /c d/y.pdf], then ./z.mp4";
    assert_eq!(candidates(text), ["/a b/x.png", "/c d/y.pdf", "./z.mp4"]);
}

#[test]
fn resolves_only_existing_allowed_files() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let cwd = dir.path().join("proj");
    let spaced = touch(&home.join("My Drive/a b.png"), b"png");
    let rel = touch(&cwd.join("out/v.mp4"), b"mp4");
    touch(&cwd.join(".hidden.png"), b"x");
    std::fs::create_dir_all(cwd.join("dir.png")).unwrap();

    assert_eq!(resolve("~/My Drive/a b.png", None, &home), Some(spaced.clone()));
    assert_eq!(resolve(&format!("file://{}", home.join("My%20Drive/a%20b.png").display()), None, &home), Some(spaced.clone()));
    assert_eq!(resolve("out/v.mp4", Some(&cwd), &home), Some(rel.clone()));
    assert_eq!(resolve("./out/v.mp4", Some(&cwd), &home), Some(rel));
    assert_eq!(resolve("out/v.mp4", None, &home), None, "relative needs the session's folder");
    assert_eq!(resolve(".hidden.png", Some(&cwd), &home), None, "dotfile");
    assert_eq!(resolve("dir.png", Some(&cwd), &home), None, "a folder");
    assert_eq!(resolve("missing.png", Some(&cwd), &home), None);
    // A link with an allowed name to a file of another kind is judged by where it leads.
    #[cfg(unix)]
    {
        let secret = touch(&cwd.join("secret.txt"), b"key");
        std::os::unix::fs::symlink(&secret, cwd.join("innocent.png")).unwrap();
        assert_eq!(resolve("innocent.png", Some(&cwd), &home), None);
    }
}

#[test]
fn attach_lists_files_on_messages_only() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let img = touch(&home.join("pics/cat.jpg"), b"meow");
    let mut known = HashSet::new();

    let mut item = json!({ "id": "a", "kind": "assistant", "text": "Here: ~/pics/cat.jpg and again `~/pics/cat.jpg`, plus ~/pics/none.jpg" });
    attach(&mut item, None, &home, &mut known);
    assert_eq!(item["files"], json!([{ "path": img.to_string_lossy(), "name": "cat.jpg", "size": 4, "kind": "image" }]));
    assert!(known.contains(&img));

    let mut call = json!({ "id": "c", "kind": "tool_call", "text": "~/pics/cat.jpg" });
    attach(&mut call, None, &home, &mut known);
    assert!(call.get("files").is_none());
    let mut plain = json!({ "id": "p", "kind": "assistant", "text": "nothing here" });
    attach(&mut plain, None, &home, &mut known);
    assert!(plain.get("files").is_none());
}

#[test]
fn chunks_of_listed_files_only() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..(CHUNK + 10)).map(|i| (i % 251) as u8).collect();
    let file = touch(&dir.path().join("big.mov"), &data);
    let other = touch(&dir.path().join("other.mov"), b"x");
    let path = file.to_string_lossy().into_owned();
    let mut known = HashSet::new();
    assert_eq!(read_chunk(&path, 0, &known), Err("unknown_file"));
    known.insert(file.clone());

    let decode = |v: &serde_json::Value| base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap()).unwrap();
    let first = read_chunk(&path, 0, &known).unwrap();
    assert_eq!((first["size"].as_u64(), first["offset"].as_u64()), (Some(CHUNK + 10), Some(0)));
    assert_eq!(decode(&first), &data[..CHUNK as usize]);
    let last = read_chunk(&path, CHUNK, &known).unwrap();
    assert_eq!(decode(&last), &data[CHUNK as usize..]);
    assert_eq!(decode(&read_chunk(&path, CHUNK + 10, &known).unwrap()), b"", "the end: empty");
    assert_eq!(read_chunk(&path, CHUNK + 11, &known), Err("bad_offset"));
    assert_eq!(read_chunk(&other.to_string_lossy(), 0, &known), Err("unknown_file"));

    // Swapped for a link after it was listed: refused.
    #[cfg(unix)]
    {
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        assert_eq!(read_chunk(&path, 0, &known), Err("unknown_file"));
    }
}

#[test]
fn too_large_files_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = touch(&dir.path().join("huge.mp4"), b"");
    std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(MAX_BYTES + 1).unwrap();
    let known = HashSet::from([file.clone()]);
    assert_eq!(read_chunk(&file.to_string_lossy(), 0, &known), Err("too_large"));
}
