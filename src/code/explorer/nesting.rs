//! File nesting (VS Code's `explorer.fileNesting`): files of one folder shown under a related file, `a.js` under
//! `a.ts`, the lockfiles under `package.json`. A rule is a parent pattern with at most one `*` and child patterns
//! that may use `${capture}` (what the `*` matched), `${basename}` (`file` of `file.ts`), `${extname}` (`ts`),
//! `${dirname}` (the folder's name) and one `*` of their own. Chains flatten: `a.js.map` under `a.js` under `a.ts`
//! all show under `a.ts`. Only files nest, never folders.

use std::collections::{HashMap, HashSet};

/// VS Code's default `explorer.fileNesting.patterns`, plus Cargo and `.env` files.
pub const DEFAULT_PATTERNS: &[(&str, &str)] = &[
    ("*.ts", "${capture}.js, ${capture}.d.ts, ${capture}.js.map"),
    ("*.js", "${capture}.js.map, ${capture}.min.js, ${capture}.d.ts"),
    ("*.jsx", "${capture}.js"),
    ("*.tsx", "${capture}.ts"),
    ("tsconfig.json", "tsconfig.*.json"),
    ("package.json", "package-lock.json, yarn.lock, pnpm-lock.yaml, bun.lockb, bun.lock"),
    ("Cargo.toml", "Cargo.lock"),
    (".env", "*.env, .env.*"),
];

#[derive(Clone, Debug)]
pub struct Nesting {
    rules: Vec<(String, Vec<String>)>,
}

impl Default for Nesting {
    fn default() -> Self {
        Self::new(DEFAULT_PATTERNS)
    }
}

impl Nesting {
    /// Rules as in the setting: parent pattern → comma-separated child patterns.
    pub fn new(patterns: &[(&str, &str)]) -> Self {
        let rules = patterns
            .iter()
            .map(|(parent, children)| (parent.to_string(), children.split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()))
            .collect();
        Self { rules }
    }

    /// For the file names of one folder (named `dirname`): each parent with the names nested under it, in the
    /// order given. Files nothing nests under, and files shown under a parent, have no entry of their own.
    pub fn nest(&self, names: &[&str], dirname: &str) -> HashMap<String, Vec<String>> {
        let present: HashSet<&str> = names.iter().copied().collect();
        // Every parent a name could have, in the order of `names` (the first wins).
        let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
        for &parent in names {
            for (pattern, children) in &self.rules {
                let Some(capture) = glob(pattern, parent) else { continue };
                for child in children {
                    let child = substitute(child, capture, parent, dirname);
                    let mut add = |c: &str| {
                        if let Some(&c) = present.get(c)
                            && c != parent
                        {
                            let list = parents.entry(c).or_default();
                            if !list.contains(&parent) {
                                list.push(parent);
                            }
                        }
                    };
                    if child.contains('*') {
                        for &n in names {
                            if glob(&child, n).is_some() {
                                add(n);
                            }
                        }
                    } else {
                        add(&child);
                    }
                }
            }
        }
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for &name in names {
            if let Some(root) = root_of(name, &parents) {
                out.entry(root.to_string()).or_default().push(name.to_string());
            }
        }
        out
    }
}

/// The top of `name`'s chain of parents, or `None` when it has no parent or the chain is a cycle (then it stays
/// at the top itself).
fn root_of<'a>(name: &'a str, parents: &HashMap<&'a str, Vec<&'a str>>) -> Option<&'a str> {
    let mut seen = HashSet::from([name]);
    let mut cur = name;
    while let Some(&p) = parents.get(cur).and_then(|l| l.first()) {
        if !seen.insert(p) {
            return None;
        }
        cur = p;
    }
    (cur != name).then_some(cur)
}

/// What the one `*` of `pattern` matched in `name` (`""` for a pattern without one), or `None` for no match.
fn glob<'a>(pattern: &str, name: &'a str) -> Option<&'a str> {
    match pattern.split_once('*') {
        None => (pattern == name).then_some(""),
        Some((pre, suf)) => {
            (name.len() >= pre.len() + suf.len() && name.starts_with(pre) && name.ends_with(suf)).then(|| &name[pre.len()..name.len() - suf.len()])
        }
    }
}

fn substitute(pattern: &str, capture: &str, parent: &str, dirname: &str) -> String {
    let (basename, extname) = match parent.rfind('.') {
        Some(dot) if dot >= 1 => (&parent[..dot], &parent[dot + 1..]),
        _ => (parent, ""),
    };
    pattern.replace("${capture}", capture).replace("${basename}", basename).replace("${extname}", extname).replace("${dirname}", dirname)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nest(n: &Nesting, names: &[&str]) -> Vec<(String, Vec<String>)> {
        let mut v: Vec<(String, Vec<String>)> = n.nest(names, "dir").into_iter().collect();
        v.sort();
        v
    }

    fn entry(parent: &str, children: &[&str]) -> (String, Vec<String>) {
        (parent.into(), children.iter().map(|c| c.to_string()).collect())
    }

    #[test]
    fn defaults() {
        let n = Nesting::default();
        let names = [
            "Cargo.lock", "Cargo.toml", "a.ts", "a.js", "a.d.ts", "a.js.map", "b.js", "b.min.js", "package.json", "yarn.lock", "bun.lock",
            "tsconfig.json", "tsconfig.node.json", ".env", ".env.local", "prod.env", "README.md",
        ];
        assert_eq!(
            nest(&n, &names),
            [
                entry(".env", &[".env.local", "prod.env"]),
                entry("Cargo.toml", &["Cargo.lock"]),
                entry("a.ts", &["a.js", "a.d.ts", "a.js.map"]),
                entry("b.js", &["b.min.js"]),
                entry("package.json", &["yarn.lock", "bun.lock"]),
                entry("tsconfig.json", &["tsconfig.node.json"]),
            ]
        );
    }

    #[test]
    fn chains_flatten_to_the_top_parent() {
        let n = Nesting::default();
        // x.ts nests under x.tsx, and x.js under x.ts: both under x.tsx.
        assert_eq!(nest(&n, &["x.js", "x.ts", "x.tsx"]), [entry("x.tsx", &["x.js", "x.ts"])]);
    }

    #[test]
    fn no_parent_no_nesting() {
        let n = Nesting::default();
        assert!(nest(&n, &["a.js.map", "Cargo.lock", "yarn.lock"]).is_empty());
    }

    #[test]
    fn tokens_and_cycles() {
        let n = Nesting::new(&[("*.md", "${basename}.pdf, ${dirname}.txt"), ("a", "b"), ("b", "a")]);
        assert_eq!(nest(&n, &["notes.md", "notes.pdf", "dir.txt"]), [entry("notes.md", &["notes.pdf", "dir.txt"])]);
        // a and b are each other's parent: neither nests.
        assert!(nest(&n, &["a", "b"]).is_empty());
    }

    #[test]
    fn globs() {
        assert_eq!(glob("*.ts", "a.b.ts"), Some("a.b"));
        assert_eq!(glob("*.ts", ".ts"), Some(""));
        assert_eq!(glob("*.ts", "a.tsx"), None);
        assert_eq!(glob("tsconfig.*.json", "tsconfig.json"), None);
        assert_eq!(glob("package.json", "package.json"), Some(""));
    }
}
