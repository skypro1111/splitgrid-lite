// Folder paths in the folder picker (PROTOCOL.md `listDir`): shown with `~` for the home folder,
// split into breadcrumbs. Port of `DirPath.swift` / `remote/lib/dirpath.ts`.

fn trim_trailing_slashes(s: &str) -> &str {
    s.trim_end_matches('/')
}

/// `/Users/me/src` → `~/src` when it is under the home folder.
#[uniffi::export]
pub fn tilde_path(path: String, home: Option<String>) -> String {
    let Some(home) = home else {
        return path;
    };
    if home == "/" {
        return path;
    }
    let h = trim_trailing_slashes(&home);
    if path == h {
        return "~".to_string();
    }
    if let Some(rest) = path.strip_prefix(h)
        && rest.starts_with('/')
    {
        return format!("~{rest}");
    }
    path
}

#[uniffi::export]
pub fn join_path(dir: String, name: String) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Crumb {
    pub label: String,
    pub path: String,
}

/// The crumbs of a listed folder: `~` and what follows when under home, else `/` and the segments.
#[uniffi::export]
pub fn path_crumbs(path: String, home: String) -> Vec<Crumb> {
    let h = trim_trailing_slashes(&home);
    let under_home = !h.is_empty() && h != "/" && (path == h || path.strip_prefix(h).is_some_and(|r| r.starts_with('/')));
    let mut out = Vec::new();
    let mut base: String;
    let rest: &str;
    if under_home {
        out.push(Crumb {
            label: "~".to_string(),
            path: h.to_string(),
        });
        base = h.to_string();
        rest = &path[h.len()..];
    } else {
        out.push(Crumb {
            label: "/".to_string(),
            path: "/".to_string(),
        });
        base = String::new();
        rest = &path;
    }
    for seg in rest.split('/').filter(|s| !s.is_empty()) {
        base.push('/');
        base.push_str(seg);
        out.push(Crumb {
            label: seg.to_string(),
            path: base.clone(),
        });
    }
    out
}
