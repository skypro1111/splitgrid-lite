use crate::json_util::js_trim;
use crate::relay::RelayTarget;

/// The largest file the relay sends (and Lite reads): 100 MiB.
pub const MAX_FILE_BYTES: f64 = 100.0 * 1024.0 * 1024.0;

/// Encodes a query parameter value, keeping URL query-safe characters like `URLComponents` does
/// (notably `/` stays literal, while spaces, `+`, `&`, `=`, `?`, `#`, `%` are percent-encoded).
pub(crate) fn encode_query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b':');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `GET /api/file` on the relay: the socket's host over https (http for the dev relay), with the file's address.
#[uniffi::export]
pub fn file_url(target: RelayTarget, producer_id: String, session_id: String, path: String) -> Option<String> {
    let base = target.http_base()?;
    Some(format!(
        "{base}/api/file?producer={}&session={}&path={}",
        encode_query_value(&producer_id),
        encode_query_value(&session_id),
        encode_query_value(&path)
    ))
}

/// What went wrong opening a file, in words for the chip.
#[uniffi::export]
pub fn file_failure(status: i32, error: Option<String>) -> String {
    match (status, error.as_deref()) {
        (403, Some("files_disabled" | "opening files is off in this window")) => {
            "Opening files is off on the Mac: Lite → Settings → Remote.".to_string()
        }
        (413, _) => "Too large: files up to 100 MB open on the phone.".to_string(),
        (404, Some("unknown session" | "unknown_session")) => "The session is gone.".to_string(),
        (404, _) => "The file is gone, or the Mac no longer offers it.".to_string(),
        (429, _) => "Too many files at once; try again shortly.".to_string(),
        (401, _) => "Sign in again to open files.".to_string(),
        (503, _) => "The window is offline.".to_string(),
        (504, _) => "The Mac didn't answer.".to_string(),
        (_, Some(err)) => format!("Couldn't get the file ({err})."),
        (_, None) => format!("Couldn't get the file (HTTP {status})."),
    }
}

/// A file size formatted for a chip: `"820 KB"`, `"12.4 MB"` (decimal units, matching `ByteCountFormatter(.file)`).
#[uniffi::export]
pub fn file_size_text(bytes: f64) -> String {
    let b = bytes.max(0.0);
    if b < 1_000.0 {
        return format!("{} bytes", b as i64);
    }
    if b < 1_000_000.0 {
        return format!("{} KB", (b / 1_000.0).round() as i64);
    }
    if b < 1_000_000_000.0 {
        return format!("{:.1} MB", b / 1_000_000.0);
    }
    format!("{:.2} GB", b / 1_000_000_000.0)
}

/// A name that is safe as the last part of a local path, keeping its extension.
#[uniffi::export]
pub fn local_file_name(name: String) -> String {
    let cleaned = name.replace(['/', ':'], "_");
    let trimmed = js_trim(&cleaned);
    if trimmed.is_empty() || trimmed.starts_with('.') {
        format!("file{trimmed}")
    } else {
        trimmed.to_string()
    }
}
