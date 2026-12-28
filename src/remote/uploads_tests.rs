// Uploads stored in a temp data dir. Synthetic data only.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::*;

fn up(id: &str, ext: &str, size: u64, offset: u64, data: &[u8]) -> Upload {
    Upload { upload_id: id.into(), ext: ext.into(), size, offset, data: data.to_vec() }
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

#[test]
fn an_upload_is_stored_chunk_by_chunk() {
    let data = tempfile::tempdir().unwrap();
    let mut u = Uploads::new(data.path().into());
    let now = Instant::now();
    assert_eq!(u.chunk("s1", up("up-00001", "png", 6, 0, b"PNG"), now), Ok(json!({ "received": 3 })));
    assert_eq!(u.in_progress(), 1);
    let done = u.chunk("s1", up("up-00001", "png", 6, 3, b"!!!"), now).unwrap();
    assert_eq!(u.in_progress(), 0);
    assert_eq!(done["size"], 6);
    let path = PathBuf::from(done["path"].as_str().unwrap());
    assert_eq!(path.parent().unwrap(), data.path().join("remote-uploads/s1"));
    assert_eq!(std::fs::read(&path).unwrap(), b"PNG!!!");
    // `<YYYYmmdd-HHMMSS>-<6 random>.png`: nothing of the viewer's but the extension.
    let name = path.file_name().unwrap().to_str().unwrap();
    assert_eq!(name.len(), "20261217-101500-abc123.png".len(), "{name}");
    let b = name.as_bytes();
    assert!(b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit) && b[8] == b'-' && b[15] == b'-', "{name}");
    assert!(name.ends_with(".png"));
    #[cfg(unix)]
    assert_eq!((mode(&path), mode(path.parent().unwrap()), mode(&data.path().join("remote-uploads"))), (0o600, 0o700, 0o700));

    // An empty file is one empty chunk; a second upload in the same second gets its own name.
    let empty = u.chunk("s1", up("up-00002", "txt", 0, 0, b""), now).unwrap();
    assert_eq!(empty["size"], 0);
    assert_ne!(empty["path"], done["path"]);
    assert_eq!(std::fs::read(empty["path"].as_str().unwrap()).unwrap(), b"");
}

#[cfg(unix)]
#[test]
fn a_folder_left_loose_is_tightened() {
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(data.path().join("remote-uploads/s1")).unwrap();
    std::fs::set_permissions(data.path().join("remote-uploads"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(data.path().join("remote-uploads/s1"), std::fs::Permissions::from_mode(0o777)).unwrap();
    let mut u = Uploads::new(data.path().into());
    u.chunk("s1", up("up-00001", "png", 1, 0, b"x"), Instant::now()).unwrap();
    assert_eq!((mode(&data.path().join("remote-uploads")), mode(&data.path().join("remote-uploads/s1"))), (0o700, 0o700));
}

#[test]
fn a_chunk_out_of_line_ends_the_upload() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().join("remote-uploads/s1");
    let mut u = Uploads::new(data.path().into());
    let now = Instant::now();
    let start = |u: &mut Uploads, id: &str| u.chunk("s1", up(id, "png", 6, 0, b"PNG"), now);

    // A new upload starts at 0.
    assert_eq!(u.chunk("s1", up("up-00001", "png", 6, 3, b"PNG"), now), Err("bad_upload"));
    assert!(files_in(&dir).is_empty());

    // A gap, a repeat, another size, ext or session: the partial file goes, and the upload with it.
    let cases: [(&str, Upload); 5] = [
        ("s1", up("up-00001", "png", 6, 4, b"!!")),
        ("s1", up("up-00001", "png", 6, 0, b"PNG")),
        ("s1", up("up-00001", "png", 7, 3, b"!!!")),
        ("s1", up("up-00001", "jpg", 6, 3, b"!!!")),
        ("s2", up("up-00001", "png", 6, 3, b"!!!")),
    ];
    for (session, next) in cases {
        start(&mut u, "up-00001").unwrap();
        assert_eq!(files_in(&dir).len(), 1);
        assert_eq!(u.chunk(session, next.clone(), now), Err("bad_upload"), "{session} {next:?}");
        assert!(files_in(&dir).is_empty(), "the partial is deleted");
        assert_eq!(u.in_progress(), 0);
        // What follows is a chunk of an unknown upload.
        assert_eq!(u.chunk("s1", up("up-00001", "png", 6, 3, b"!!!"), now), Err("bad_upload"));
    }
}

#[test]
fn a_session_id_must_be_a_plain_name() {
    for ok in ["s1", "0f8a2c1e-7b9d-4e3a-9c2f-1a2b3c4d5e6f", "a.b_c-d"] {
        assert!(session_ok(ok), "{ok}");
    }
    for bad in ["", ".", "..", ".hidden", "a/b", "s1/agent-1", "../x", "a b", "a\0b", &"x".repeat(129)] {
        assert!(!session_ok(bad), "{bad:?}");
    }
    let data = tempfile::tempdir().unwrap();
    let mut u = Uploads::new(data.path().into());
    assert_eq!(u.chunk("../s1", up("up-00001", "png", 1, 0, b"x"), Instant::now()), Err("bad_upload"));
    assert!(!data.path().join("remote-uploads").exists());
}

#[cfg(unix)]
#[test]
fn links_in_the_folder_are_never_followed() {
    let data = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let mut u = Uploads::new(data.path().into());
    let now = Instant::now();

    // The uploads folder is a link.
    std::os::unix::fs::symlink(elsewhere.path(), data.path().join("remote-uploads")).unwrap();
    assert_eq!(u.chunk("s1", up("up-00001", "png", 1, 0, b"x"), now), Err("write_failed"));
    assert!(files_in(elsewhere.path()).is_empty());
    std::fs::remove_file(data.path().join("remote-uploads")).unwrap();

    // A session's folder is a link.
    std::fs::create_dir(data.path().join("remote-uploads")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), data.path().join("remote-uploads/s1")).unwrap();
    assert_eq!(u.chunk("s1", up("up-00001", "png", 1, 0, b"x"), now), Err("write_failed"));
    assert!(files_in(elsewhere.path()).is_empty());

    // Another session is unaffected.
    assert!(u.chunk("s2", up("up-00001", "png", 1, 0, b"x"), now).is_ok());
}

#[test]
fn idle_and_dropped_uploads_leave_nothing_behind() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().join("remote-uploads/s1");
    let mut u = Uploads::new(data.path().into());
    let t0 = Instant::now();
    u.chunk("s1", up("up-00001", "png", 6, 0, b"PNG"), t0).unwrap();
    u.chunk("s1", up("up-00002", "png", 6, 0, b"PNG"), t0 + Duration::from_secs(30)).unwrap();
    u.expire(t0 + IDLE - Duration::from_secs(1));
    assert_eq!((u.in_progress(), files_in(&dir).len()), (2, 2));
    u.expire(t0 + IDLE);
    assert_eq!((u.in_progress(), files_in(&dir).len()), (1, 1), "only the idle one");
    assert_eq!(u.chunk("s1", up("up-00001", "png", 6, 3, b"!!!"), t0 + IDLE), Err("bad_upload"), "it is gone");

    u.abort_all();
    assert!(files_in(&dir).is_empty());
    u.chunk("s1", up("up-00003", "png", 6, 0, b"PNG"), t0).unwrap();
    drop(u);
    assert!(files_in(&dir).is_empty(), "the producer ending drops its partials");
}

#[test]
fn the_folder_is_held_to_its_quota() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path().join("remote-uploads");
    let mut u = Uploads::new(data.path().into());
    let now = Instant::now();

    // Bytes: what is kept, plus what uploads in progress still have to write, plus the new one.
    std::fs::create_dir_all(root.join("old")).unwrap();
    let big = File::create(root.join("old/big.bin")).unwrap();
    big.set_len(QUOTA_BYTES - 100).unwrap();
    assert_eq!(usage(&root), (QUOTA_BYTES - 100, 1));
    u.chunk("s1", up("up-00001", "bin", 60, 0, b"a"), now).unwrap();
    assert_eq!(u.chunk("s1", up("up-00002", "bin", 41, 0, b"b"), now), Err("quota"), "59 + 1 already counted");
    assert!(u.chunk("s1", up("up-00003", "bin", 40, 0, b"c"), now).is_ok(), "exactly full");
    assert!(u.chunk("s1", up("up-00001", "bin", 60, 1, &[0; 59]), now).is_ok(), "a started upload goes on");
    u.abort_all();
    std::fs::remove_file(root.join("old/big.bin")).unwrap();

    // Files (the upload completed above is one).
    for i in 0..QUOTA_FILES - 2 {
        std::fs::write(root.join(format!("old/{i}.txt")), b"").unwrap();
    }
    let (_, n) = usage(&root);
    assert_eq!(n, QUOTA_FILES - 1);
    u.chunk("s1", up("up-00004", "png", 2, 0, b"x"), now).unwrap();
    assert_eq!(u.chunk("s1", up("up-00005", "png", 1, 0, b"x"), now), Err("quota"), "the partial counts");
    u.abort_all();
    assert!(u.chunk("s1", up("up-00005", "png", 1, 0, b"x"), now).is_ok());
    assert_eq!(u.chunk("s1", up("up-00006", "png", 1, 0, b"x"), now), Err("quota"));
}

#[test]
fn only_a_few_uploads_at_once() {
    let data = tempfile::tempdir().unwrap();
    let mut u = Uploads::new(data.path().into());
    let now = Instant::now();
    for i in 0..OPEN_MAX {
        u.chunk("s1", up(&format!("up-{i:05}"), "png", 2, 0, b"x"), now).unwrap();
    }
    assert_eq!(u.chunk("s1", up("up-99999", "png", 2, 0, b"x"), now), Err("quota"));
}

#[test]
fn old_files_are_pruned() {
    let data = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = data.path().join("remote-uploads");
    let now = SystemTime::now();
    let old = now - KEEP - Duration::from_secs(60);
    let age = |p: &Path, t: SystemTime| {
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            std::fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(p).unwrap()
        };
        #[cfg(not(windows))]
        let file = File::open(p).unwrap();
        file.set_modified(t).unwrap();
    };

    std::fs::create_dir_all(root.join("s1")).unwrap();
    std::fs::create_dir_all(root.join("s2")).unwrap();
    std::fs::create_dir_all(root.join("s3")).unwrap();
    std::fs::write(root.join("s1/old.png"), b"old").unwrap();
    std::fs::write(root.join("s1/new.png"), b"new").unwrap();
    std::fs::write(root.join("s2/old.png"), b"old").unwrap();
    std::fs::write(outside.path().join("keep.png"), b"not ours").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), root.join("linked")).unwrap();
    age(&root.join("s1/old.png"), old);
    age(&root.join("s2/old.png"), old);
    age(&outside.path().join("keep.png"), old);

    assert_eq!(prune(&root, now), 2);
    assert!(!root.join("s1/old.png").exists() && root.join("s1/new.png").exists());
    assert!(outside.path().join("keep.png").exists(), "a link is not followed");
    // s2 is empty now but was just changed (by the prune itself); it goes on a later run, as does s3 once old.
    assert!(root.join("s2").exists() && root.join("s3").exists());
    age(&root.join("s2"), old);
    age(&root.join("s1"), old);
    assert_eq!(prune(&root, now), 0);
    assert!(!root.join("s2").exists(), "an old empty folder goes");
    assert!(root.join("s1").exists(), "a folder with files stays");
    assert!(root.join("s3").exists(), "a fresh empty folder stays (an upload may be starting in it)");

    // No folder: nothing to do.
    assert_eq!(prune(&data.path().join("missing"), now), 0);
}
