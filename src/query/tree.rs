//! The database explorer (ConnectionTree.tsx, DataGrip's Database Explorer):
//! every saved connection → its databases → schemas → Tables / Views /
//! Routines / Sequences → tables → columns, indexes, foreign keys. What is
//! loaded lives in a `Forest`; `TreeState` (expanded nodes, selection, find)
//! flattens it into the rows the virtual list draws, and moves through them
//! from the keyboard, VS Code's explorer style (the Code pane's `explorer::keys`):
//! a click selects and sets the anchor, ⌘-click toggles, ⇧-click and ⇧-arrows
//! select a range; typing starts a find over everything loaded, with the matched
//! characters marked. Plain data, no gpui: the pane does the loading.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use crate::code::explorer::find::match_name;

use gpui_kit::UniformListScrollHandle;
use sql_core::{Catalog, ColumnInfo, Routine, Schema, Table, TableKind, TableRef};

/// Joins the parts of a node key (names may hold any printable character).
const SEP: char = '\u{1f}';

pub fn key(parts: &[&str]) -> String {
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push(SEP);
        }
        out.push_str(p);
    }
    out
}

pub fn conn_key(id: &str) -> String {
    key(&["c", id])
}

pub fn db_key(id: &str, db: &str) -> String {
    key(&["d", id, db])
}

/// The parts of a key: its kind first.
pub fn parts(k: &str) -> Vec<&str> {
    k.split(SEP).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Loading,
    Failed(String),
    Ready(T),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConnStatus {
    Idle,
    Connecting,
    Failed(String),
    Open,
}

/// One database of an open connection.
#[derive(Clone, Debug, PartialEq)]
pub enum DbState {
    Connecting,
    Introspecting,
    Ready { catalog: Arc<Catalog>, refreshing: bool },
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConnEntry {
    pub id: String,
    pub label: String,
    pub dialect: String,
    pub address: String,
    /// SQLite: no database level, the catalog hangs off the connection.
    pub flat: bool,
    pub status: ConnStatus,
    /// The database the connection's own session is on.
    pub default_db: String,
    pub databases: Load<Vec<String>>,
    pub dbs: HashMap<String, DbState>,
}

impl ConnEntry {
    pub fn new(id: &str, label: &str, dialect: &str, address: &str, flat: bool, default_db: &str) -> Self {
        ConnEntry {
            id: id.into(),
            label: label.into(),
            dialect: dialect.into(),
            address: address.into(),
            flat,
            status: ConnStatus::Idle,
            default_db: default_db.into(),
            databases: Load::Loading,
            dbs: HashMap::new(),
        }
    }

    pub fn catalog(&self, db: &str) -> Option<&Arc<Catalog>> {
        match self.dbs.get(db) {
            Some(DbState::Ready { catalog, .. }) => Some(catalog),
            _ => None,
        }
    }

    /// The databases the tree lists: the server's, with the default one first
    /// when the server didn't list it (or listing failed).
    pub fn listed(&self) -> Vec<String> {
        let mut out = match &self.databases {
            Load::Ready(list) => list.clone(),
            _ => Vec::new(),
        };
        if !self.default_db.is_empty() && !out.contains(&self.default_db) {
            out.insert(0, self.default_db.clone());
        }
        out
    }

    pub fn reset(&mut self) {
        self.status = ConnStatus::Idle;
        self.databases = Load::Loading;
        self.dbs.clear();
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Forest {
    pub conns: Vec<ConnEntry>,
}

impl Forest {
    pub fn conn(&self, id: &str) -> Option<&ConnEntry> {
        self.conns.iter().find(|c| c.id == id)
    }

    pub fn conn_mut(&mut self, id: &str) -> Option<&mut ConnEntry> {
        self.conns.iter_mut().find(|c| c.id == id)
    }

    pub fn catalog(&self, id: &str, db: &str) -> Option<&Arc<Catalog>> {
        self.conn(id)?.catalog(db)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Tables,
    Views,
    Routines,
    Sequences,
}

impl Group {
    fn key(self) -> &'static str {
        match self {
            Group::Tables => "tables",
            Group::Views => "views",
            Group::Routines => "routines",
            Group::Sequences => "sequences",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Tables => "Tables",
            Group::Views => "Views",
            Group::Routines => "Routines",
            Group::Sequences => "Sequences",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Indexes,
    ForeignKeys,
}

impl Folder {
    pub fn label(self) -> &'static str {
        match self {
            Folder::Indexes => "Indexes",
            Folder::ForeignKeys => "Foreign keys",
        }
    }
}

/// Where a node's objects live: a connection and one of its databases.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Scope {
    pub conn: String,
    pub db: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Conn { id: String, label: String, dialect: String, address: String, status: ConnStatus, active: bool },
    Database { scope: Scope, default: bool, active: bool, loading: bool },
    Schema { scope: Scope, name: String, tables: usize, default: bool },
    Group { group: Group, count: usize },
    Table { scope: Scope, table: TableRef, kind: TableKind, columns: usize, rows: Option<u64>, comment: Option<String> },
    Column { column: ColumnInfo, pk: bool, fk: bool },
    Folder { folder: Folder, count: usize },
    Index { name: String, columns: Vec<String>, unique: bool },
    ForeignKey { name: String, columns: Vec<String>, target: String },
    Routine(Routine),
    Sequence(String),
    /// Connecting…, an error (with what Retry does), "Not connected".
    Message { text: String, error: bool, busy: bool, retry: Option<(String, Option<String>)> },
}

impl Node {
    /// The name type-to-search matches.
    pub fn name(&self) -> &str {
        match self {
            Node::Conn { label, .. } => label,
            Node::Database { scope, .. } => &scope.db,
            Node::Schema { name, .. } | Node::Index { name, .. } | Node::ForeignKey { name, .. } | Node::Sequence(name) => name,
            Node::Group { group, .. } => group.label(),
            Node::Table { table, .. } => &table.name,
            Node::Column { column, .. } => &column.name,
            Node::Folder { folder, .. } => folder.label(),
            Node::Routine(r) => &r.name,
            Node::Message { .. } => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub key: String,
    pub depth: usize,
    pub node: Node,
    pub expandable: bool,
    pub expanded: bool,
    /// While finding: the bytes of the name that match (`None`: shown only for what is below it).
    pub hits: Option<Vec<Range<usize>>>,
}

#[derive(Default)]
pub struct TreeState {
    pub expanded: HashSet<String>,
    /// The row the keyboard is on.
    pub focused: Option<String>,
    /// Where a ⇧ range starts.
    pub anchor: Option<String>,
    pub selected: BTreeSet<String>,
    /// Find in the tree: what is typed (`Some("")` just opened).
    pub find: Option<String>,
    pub scroll: UniformListScrollHandle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// ⌘ (or Ctrl).
    pub cmd: bool,
    pub shift: bool,
}

/// What a key press in the tree asks of the pane.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// The focus or selection moved (already applied).
    Moved,
    Expand(String),
    Collapse(String),
    /// Enter / double-click: the node's default action.
    Activate(String),
    /// ⌘C: copy these names.
    Copy(Vec<String>),
    /// A typed character opened find: focus its first match ([`TreeState::focus_first_match`]).
    FindStarted,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Space,
}

impl NavKey {
    pub fn parse(key: &str) -> Option<NavKey> {
        Some(match key {
            "up" => NavKey::Up,
            "down" => NavKey::Down,
            "left" => NavKey::Left,
            "right" => NavKey::Right,
            "home" => NavKey::Home,
            "end" => NavKey::End,
            "pageup" => NavKey::PageUp,
            "pagedown" => NavKey::PageDown,
            "enter" => NavKey::Enter,
            "space" => NavKey::Space,
            _ => return None,
        })
    }
}

/// How a table of `schema` is referred to: unqualified in the default schema.
pub fn table_ref(catalog: &Catalog, schema: &str, table: &str) -> TableRef {
    let default = catalog.search_path.first().map(String::as_str);
    TableRef::new((default != Some(schema)).then_some(schema), table)
}

fn is_view(t: &Table) -> bool {
    matches!(t.kind, TableKind::View | TableKind::MaterializedView)
}

/// The find query; `matches` with an empty one is always true.
struct Filter(String);

impl Filter {
    fn on(&self) -> bool {
        !self.0.is_empty()
    }

    fn matches(&self, name: &str) -> bool {
        self.0.is_empty() || match_name(&self.0, name).is_some()
    }

    fn schema_has(&self, s: &Schema) -> bool {
        s.tables.iter().any(|t| self.matches(&t.name)) || s.routines.iter().any(|r| self.matches(&r.name)) || s.sequences.iter().any(|q| self.matches(q))
    }

    fn catalog_has(&self, c: &Catalog) -> bool {
        self.on() && c.schemas.iter().any(|s| self.schema_has(s))
    }
}

impl TreeState {
    #[cfg(test)]
    pub fn toggle(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
    }

    pub fn expand(&mut self, key: String) {
        self.expanded.insert(key);
    }

    /// A catalog seen for the first time in its scope: open the default schema and its tables.
    pub fn on_catalog(&mut self, conn: &str, db: &str, catalog: &Catalog) {
        let prefixes = [key(&["s", conn, db, ""]), key(&["g", conn, db, ""])];
        if self.expanded.iter().any(|k| prefixes.iter().any(|p| k.starts_with(p.as_str()))) {
            return;
        }
        let first = catalog.search_path.iter().find(|s| catalog.schema(s).is_some()).or(catalog.schemas.first().map(|s| &s.name));
        if let Some(s) = first {
            self.expanded.insert(key(&["s", conn, db, s]));
            self.expanded.insert(key(&["g", conn, db, s, Group::Tables.key()]));
        }
    }

    /// Forget the expansion of nodes inside a connection (it was deleted).
    pub fn forget(&mut self, conn: &str) {
        self.expanded.retain(|k| parts(k).get(1) != Some(&conn));
    }

    /// The rows to draw. `active`: the connection and database the console runs on.
    pub fn rows(&self, forest: &Forest, active: Option<(&str, &str)>) -> Vec<TreeRow> {
        let f = Filter(self.find.clone().unwrap_or_default());
        let mut out = self.walk(forest, active, &f);
        if f.on() {
            for r in &mut out {
                r.hits = match_name(&f.0, r.node.name()).filter(|_| !r.node.name().is_empty());
            }
        }
        out
    }

    fn walk(&self, forest: &Forest, active: Option<(&str, &str)>, f: &Filter) -> Vec<TreeRow> {
        let mut out = Vec::new();
        for c in &forest.conns {
            let has_match = f.on()
                && (c.dbs.values().any(|d| matches!(d, DbState::Ready { catalog, .. } if f.catalog_has(catalog)))
                    || (c.status == ConnStatus::Open && !c.flat && c.listed().iter().any(|d| f.matches(d))));
            if f.on() && !has_match && !f.matches(&c.label) {
                continue;
            }
            let ckey = conn_key(&c.id);
            let open = self.expanded.contains(&ckey) || has_match;
            let is_active = active.is_some_and(|(id, _)| id == c.id);
            out.push(TreeRow {
                key: ckey.clone(),
                depth: 0,
                node: Node::Conn { id: c.id.clone(), label: c.label.clone(), dialect: c.dialect.clone(), address: c.address.clone(), status: c.status.clone(), active: is_active },
                expandable: true,
                expanded: open,
                hits: None,
            });
            if !open {
                continue;
            }
            let msg = |text: &str, error: bool, busy: bool, retry: Option<(String, Option<String>)>| TreeRow {
                key: key(&["m", &ckey]),
                depth: 1,
                node: Node::Message { text: text.into(), error, busy, retry },
                expandable: false,
                expanded: false,
                hits: None,
            };
            match &c.status {
                ConnStatus::Idle => out.push(msg("Not connected — Enter to connect", false, false, Some((c.id.clone(), None)))),
                ConnStatus::Connecting => out.push(msg("Connecting…", false, true, None)),
                ConnStatus::Failed(e) => out.push(msg(e, true, false, Some((c.id.clone(), None)))),
                ConnStatus::Open if c.flat => self.db_children(c, &c.default_db, 1, f, &mut out),
                ConnStatus::Open => self.databases(c, active, f, &mut out),
            }
        }
        out
    }

    fn databases(&self, c: &ConnEntry, active: Option<(&str, &str)>, f: &Filter, out: &mut Vec<TreeRow>) {
        if c.databases == Load::Loading && c.default_db.is_empty() {
            out.push(TreeRow { key: key(&["m", &conn_key(&c.id)]), depth: 1, node: Node::Message { text: "Loading…".into(), error: false, busy: true, retry: None }, expandable: false, expanded: false, hits: None });
            return;
        }
        if let (Load::Failed(e), true) = (&c.databases, c.default_db.is_empty()) {
            out.push(TreeRow { key: key(&["m", &conn_key(&c.id)]), depth: 1, node: Node::Message { text: e.clone(), error: true, busy: false, retry: None }, expandable: false, expanded: false, hits: None });
            return;
        }
        for db in c.listed() {
            let state = c.dbs.get(&db);
            let has_match = matches!(state, Some(DbState::Ready { catalog, .. }) if f.catalog_has(catalog));
            if f.on() && !has_match && !f.matches(&db) {
                continue;
            }
            let dkey = db_key(&c.id, &db);
            let open = self.expanded.contains(&dkey) || has_match;
            let scope = Scope { conn: c.id.clone(), db: db.clone() };
            let loading = matches!(state, Some(DbState::Connecting | DbState::Introspecting | DbState::Ready { refreshing: true, .. }));
            let is_active = active == Some((c.id.as_str(), db.as_str()));
            out.push(TreeRow { key: dkey, depth: 1, node: Node::Database { scope, default: db == c.default_db, active: is_active, loading }, expandable: true, expanded: open, hits: None });
            if open {
                self.db_children(c, &db, 2, f, out);
            }
        }
    }

    fn db_children(&self, c: &ConnEntry, db: &str, depth: usize, f: &Filter, out: &mut Vec<TreeRow>) {
        let msg = |text: &str, error: bool, busy: bool, retry: Option<(String, Option<String>)>| TreeRow {
            key: key(&["m", &db_key(&c.id, db)]),
            depth,
            node: Node::Message { text: text.into(), error, busy, retry },
            expandable: false,
            expanded: false,
            hits: None,
        };
        let retry = Some((c.id.clone(), Some(db.to_owned())));
        match c.dbs.get(db) {
            None => out.push(msg("Not connected — Enter to connect", false, false, retry)),
            Some(DbState::Connecting) => out.push(msg("Connecting…", false, true, None)),
            Some(DbState::Introspecting) => out.push(msg("Loading schema…", false, true, None)),
            Some(DbState::Failed(e)) => out.push(msg(e, true, false, retry)),
            Some(DbState::Ready { catalog, .. }) => {
                let scope = Scope { conn: c.id.clone(), db: db.to_owned() };
                self.catalog(&scope, catalog, depth, f, out);
            }
        }
    }

    fn catalog(&self, scope: &Scope, catalog: &Catalog, depth: usize, f: &Filter, out: &mut Vec<TreeRow>) {
        // One schema (SQLite's main, a MySQL database): no level for it.
        let flat = catalog.schemas.len() == 1;
        let default = catalog.search_path.first();
        for schema in &catalog.schemas {
            if f.on() && !f.schema_has(schema) {
                continue;
            }
            let base = if flat {
                depth
            } else {
                let skey = key(&["s", &scope.conn, &scope.db, &schema.name]);
                let open = self.expanded.contains(&skey) || f.on();
                out.push(TreeRow {
                    key: skey,
                    depth,
                    node: Node::Schema { scope: scope.clone(), name: schema.name.clone(), tables: schema.tables.len(), default: default == Some(&schema.name) },
                    expandable: true,
                    expanded: open,
                    hits: None,
                });
                if !open {
                    continue;
                }
                depth + 1
            };
            self.groups(scope, catalog, schema, base, f, out);
        }
    }

    fn groups(&self, scope: &Scope, catalog: &Catalog, schema: &Schema, depth: usize, f: &Filter, out: &mut Vec<TreeRow>) {
        let tables: Vec<&Table> = schema.tables.iter().filter(|t| !is_view(t) && f.matches(&t.name)).collect();
        let views: Vec<&Table> = schema.tables.iter().filter(|t| is_view(t) && f.matches(&t.name)).collect();
        let routines: Vec<&Routine> = schema.routines.iter().filter(|r| f.matches(&r.name)).collect();
        let sequences: Vec<&String> = schema.sequences.iter().filter(|s| f.matches(s)).collect();
        for (group, count) in [(Group::Tables, tables.len()), (Group::Views, views.len()), (Group::Routines, routines.len()), (Group::Sequences, sequences.len())] {
            if count == 0 && (group != Group::Tables || f.on()) {
                continue;
            }
            let gkey = key(&["g", &scope.conn, &scope.db, &schema.name, group.key()]);
            let open = count > 0 && (self.expanded.contains(&gkey) || f.on());
            out.push(TreeRow { key: gkey, depth, node: Node::Group { group, count }, expandable: count > 0, expanded: open, hits: None });
            if !open {
                continue;
            }
            match group {
                Group::Tables => self.tables(scope, catalog, schema, &tables, depth + 1, out),
                Group::Views => self.tables(scope, catalog, schema, &views, depth + 1, out),
                Group::Routines => {
                    for r in &routines {
                        out.push(TreeRow {
                            key: key(&["r", &scope.conn, &scope.db, &schema.name, &format!("{}{}", r.name, r.signature)]),
                            depth: depth + 1,
                            node: Node::Routine((*r).clone()),
                            expandable: false,
                            expanded: false,
                            hits: None,
                        });
                    }
                }
                Group::Sequences => {
                    for s in &sequences {
                        out.push(TreeRow { key: key(&["q", &scope.conn, &scope.db, &schema.name, s]), depth: depth + 1, node: Node::Sequence((*s).clone()), expandable: false, expanded: false, hits: None });
                    }
                }
            }
        }
    }

    fn tables(&self, scope: &Scope, catalog: &Catalog, schema: &Schema, tables: &[&Table], depth: usize, out: &mut Vec<TreeRow>) {
        for t in tables {
            let tkey = key(&["t", &scope.conn, &scope.db, &schema.name, &t.name]);
            let open = self.expanded.contains(&tkey);
            out.push(TreeRow {
                key: tkey.clone(),
                depth,
                node: Node::Table { scope: scope.clone(), table: table_ref(catalog, &schema.name, &t.name), kind: t.kind, columns: t.columns.len(), rows: t.row_estimate, comment: t.comment.clone() },
                expandable: !t.columns.is_empty() || !t.indexes.is_empty() || !t.foreign_keys.is_empty(),
                expanded: open,
                hits: None,
            });
            if !open {
                continue;
            }
            for c in &t.columns {
                let pk = t.primary_key.contains(&c.name);
                let fk = t.foreign_keys.iter().any(|f| f.columns.contains(&c.name));
                out.push(TreeRow { key: format!("{tkey}{SEP}col{SEP}{}", c.name), depth: depth + 1, node: Node::Column { column: c.clone(), pk, fk }, expandable: false, expanded: false, hits: None });
            }
            for (folder, count) in [(Folder::Indexes, t.indexes.len()), (Folder::ForeignKeys, t.foreign_keys.len())] {
                if count == 0 {
                    continue;
                }
                let fkey = format!("{tkey}{SEP}{}", if folder == Folder::Indexes { "ix" } else { "fk" });
                let open = self.expanded.contains(&fkey);
                out.push(TreeRow { key: fkey.clone(), depth: depth + 1, node: Node::Folder { folder, count }, expandable: true, expanded: open, hits: None });
                if !open {
                    continue;
                }
                match folder {
                    Folder::Indexes => {
                        for ix in &t.indexes {
                            out.push(TreeRow {
                                key: format!("{fkey}{SEP}{}", ix.name),
                                depth: depth + 2,
                                node: Node::Index { name: ix.name.clone(), columns: ix.columns.clone(), unique: ix.unique },
                                expandable: false,
                                expanded: false,
                                hits: None,
                            });
                        }
                    }
                    Folder::ForeignKeys => {
                        for (i, fk) in t.foreign_keys.iter().enumerate() {
                            let name = if fk.name.is_empty() { format!("fk_{}", fk.columns.join("_")) } else { fk.name.clone() };
                            let target = format!("{}({})", sql_qualified(&fk.references), fk.ref_columns.join(", "));
                            out.push(TreeRow {
                                key: format!("{fkey}{SEP}{i}"),
                                depth: depth + 2,
                                node: Node::ForeignKey { name, columns: fk.columns.clone(), target },
                                expandable: false,
                                expanded: false,
                                hits: None,
                            });
                        }
                    }
                }
            }
        }
    }
}

fn sql_qualified(t: &TableRef) -> String {
    match &t.schema {
        Some(s) => format!("{s}.{}", t.name),
        None => t.name.clone(),
    }
}

fn position(rows: &[TreeRow], key: Option<&str>) -> Option<usize> {
    let key = key?;
    rows.iter().position(|r| r.key == key)
}

/// The row a key press moves the focus to, or what else it asks for (no selection logic: see
/// [`TreeState::key`]).
pub fn nav(rows: &[TreeRow], focused: Option<&str>, key: NavKey, page: usize) -> Option<Nav> {
    if rows.is_empty() {
        return None;
    }
    let Some(i) = position(rows, focused) else {
        // Nothing (visible) focused: the first arrow press picks an end.
        return match key {
            NavKey::Up | NavKey::End | NavKey::PageUp => Some(Nav::Focus(rows.len() - 1)),
            NavKey::Down | NavKey::Home | NavKey::PageDown | NavKey::Right | NavKey::Left => Some(Nav::Focus(0)),
            NavKey::Enter | NavKey::Space => None,
        };
    };
    let row = &rows[i];
    let focus = |j: usize| Some(Nav::Focus(j));
    match key {
        NavKey::Up => focus(i.saturating_sub(1)),
        NavKey::Down => focus((i + 1).min(rows.len() - 1)),
        NavKey::Home => focus(0),
        NavKey::End => focus(rows.len() - 1),
        NavKey::PageUp => focus(i.saturating_sub(page.max(1))),
        NavKey::PageDown => focus((i + page.max(1)).min(rows.len() - 1)),
        NavKey::Right if row.expandable && !row.expanded => Some(Nav::Cmd(Cmd::Expand(row.key.clone()))),
        NavKey::Right => match rows.get(i + 1) {
            Some(next) if row.expanded && next.depth > row.depth => focus(i + 1),
            _ => None,
        },
        NavKey::Left if row.expandable && row.expanded => Some(Nav::Cmd(Cmd::Collapse(row.key.clone()))),
        NavKey::Left => (0..i).rev().find(|&j| rows[j].depth < row.depth).and_then(focus),
        NavKey::Space if row.expandable => Some(Nav::Cmd(if row.expanded { Cmd::Collapse(row.key.clone()) } else { Cmd::Expand(row.key.clone()) })),
        NavKey::Space => None,
        NavKey::Enter => Some(Nav::Cmd(Cmd::Activate(row.key.clone()))),
    }
}

/// What [`nav`] asks for: focus a row (by index), or a command.
#[derive(Clone, Debug, PartialEq)]
pub enum Nav {
    Focus(usize),
    Cmd(Cmd),
}

/// The next (or previous) row with find hits from `from`, wrapping; the first one when `from` is `None`.
pub fn next_match(rows: &[TreeRow], from: Option<usize>, forward: bool) -> Option<usize> {
    let n = rows.len();
    let is_match = |r: &TreeRow| r.hits.is_some();
    let Some(from) = from else { return rows.iter().position(is_match) };
    (1..=n).map(|k| if forward { (from + k) % n } else { (from + n - k % n) % n }).find(|&i| is_match(&rows[i]))
}

impl TreeState {
    /// Whether a row is drawn selected.
    pub fn is_selected(&self, key: &str) -> bool {
        self.selected.contains(key)
    }

    /// Focus row `i`: alone in the selection (and the new anchor), or with `extend` the range from the anchor.
    pub fn focus_row(&mut self, rows: &[TreeRow], i: usize, extend: bool) {
        let Some(row) = rows.get(i) else { return };
        if extend {
            let anchor = position(rows, self.anchor.as_deref()).or(position(rows, self.focused.as_deref())).unwrap_or(i);
            let (lo, hi) = if anchor <= i { (anchor, i) } else { (i, anchor) };
            self.selected = rows[lo..=hi].iter().map(|r| r.key.clone()).collect();
            self.anchor = Some(rows[anchor].key.clone());
        } else {
            self.selected = [row.key.clone()].into();
            self.anchor = Some(row.key.clone());
        }
        self.focused = Some(row.key.clone());
    }

    /// Focus a row by key (selecting it alone).
    pub fn focus_key(&mut self, key: &str) {
        self.selected = [key.to_owned()].into();
        self.anchor = Some(key.to_owned());
        self.focused = Some(key.to_owned());
    }

    /// A click on the row `key`: ⌘ toggles it in the selection, ⇧ selects the range from the anchor (⌘⇧ adds it),
    /// a plain click selects it alone. Whether it was a plain click.
    pub fn click(&mut self, rows: &[TreeRow], key: &str, mods: Mods) -> bool {
        let Some(i) = position(rows, Some(key)) else { return false };
        if mods.shift {
            let before = std::mem::take(&mut self.selected);
            self.focus_row(rows, i, true);
            if mods.cmd {
                self.selected.extend(before);
            }
            return false;
        }
        if mods.cmd {
            self.focused = Some(key.to_owned());
            self.anchor = Some(key.to_owned());
            if !self.selected.remove(key) {
                self.selected.insert(key.to_owned());
            }
            return false;
        }
        self.focus_row(rows, i, false);
        true
    }

    /// A right-click: a row outside the selection becomes the selection.
    pub fn context_click(&mut self, key: &str) {
        if !self.selected.contains(key) {
            self.focus_key(key);
        }
        self.focused = Some(key.to_owned());
    }

    /// The selected rows' names in row order (what ⌘C copies).
    pub fn selected_names(&self, rows: &[TreeRow]) -> Vec<String> {
        rows.iter().filter(|r| self.selected.contains(&r.key) && !r.node.name().is_empty()).map(|r| r.node.name().to_owned()).collect()
    }

    /// A key press on the tree (not finding). `text` is what it types; `None` back: not the tree's key.
    pub fn key(&mut self, rows: &[TreeRow], key: &str, text: Option<&str>, mods: Mods, page: usize) -> Option<Cmd> {
        if mods.cmd {
            return match key {
                "a" => {
                    self.selected = rows.iter().map(|r| r.key.clone()).collect();
                    Some(Cmd::Moved)
                }
                "c" => Some(Cmd::Copy(self.selected_names(rows))),
                _ => None,
            };
        }
        if key == "escape" && self.selected.len() > 1 {
            // Back to the focused row alone.
            match self.focused.clone() {
                Some(f) => self.focus_key(&f),
                None => self.selected.clear(),
            }
            return Some(Cmd::Moved);
        }
        if let Some(nk) = NavKey::parse(key) {
            // ⇧ extends only the up/down family; ⇧← / ⇧→ / ⇧Enter act as without it.
            let extend = mods.shift && matches!(nk, NavKey::Up | NavKey::Down | NavKey::Home | NavKey::End | NavKey::PageUp | NavKey::PageDown);
            return match nav(rows, self.focused.as_deref(), nk, page) {
                Some(Nav::Focus(i)) => {
                    self.focus_row(rows, i, extend);
                    Some(Cmd::Moved)
                }
                Some(Nav::Cmd(c)) => Some(c),
                None => Some(Cmd::Moved),
            };
        }
        match text {
            // A printable character opens find with it.
            Some(t) if !t.is_empty() && t.chars().all(|c| !c.is_control()) && key != "escape" => {
                self.find = Some(t.to_owned());
                Some(Cmd::FindStarted)
            }
            _ => None,
        }
    }

    /// Expand every row above `key` in `rows` (its ancestors), so it shows once find closes.
    pub fn reveal(&mut self, rows: &[TreeRow], key: &str) {
        let Some(i) = position(rows, Some(key)) else { return };
        let mut depth = rows[i].depth;
        for r in rows[..i].iter().rev() {
            if r.depth < depth {
                depth = r.depth;
                if r.expandable {
                    self.expanded.insert(r.key.clone());
                }
            }
        }
    }

    /// A key while find is open, over `forest`; whether it was taken. Typing narrows to the matches and focuses
    /// the first; ↑/↓ go from match to match; Enter and Esc close find with the focused row revealed.
    pub fn find_key(&mut self, forest: &Forest, active: Option<(&str, &str)>, key: &str, text: Option<&str>, mods: Mods) -> bool {
        let Some(query) = self.find.as_mut() else { return false };
        match key {
            "escape" | "enter" => {
                let rows = self.rows(forest, active);
                self.find = None;
                if let Some(f) = self.focused.clone() {
                    self.reveal(&rows, &f);
                }
            }
            "backspace" if !mods.cmd => {
                query.pop();
            }
            "up" | "down" => {
                let rows = self.rows(forest, active);
                let from = position(&rows, self.focused.as_deref());
                if let Some(i) = next_match(&rows, from, key == "down") {
                    self.focus_row(&rows, i, false);
                }
            }
            _ => match text {
                Some(t) if !mods.cmd && !t.is_empty() && t.chars().all(|c| !c.is_control()) => {
                    query.push_str(t);
                    self.focus_first_match(forest, active);
                }
                _ => return false,
            },
        }
        true
    }

    /// Focus the first row that matches the find query.
    pub fn focus_first_match(&mut self, forest: &Forest, active: Option<(&str, &str)>) {
        let rows = self.rows(forest, active);
        if let Some(i) = next_match(&rows, None, true) {
            self.focus_row(&rows, i, false);
        }
    }
}

/// "~1.2k rows" for the tree's dim estimate.
pub fn rows_estimate(n: u64) -> String {
    match n {
        0..1000 => format!("{n} rows"),
        1000..1_000_000 => format!("~{:.1}k rows", n as f64 / 1e3),
        _ => format!("~{:.1}M rows", n as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sql_core::{ForeignKey, Index};

    fn catalog(schemas: &[&str]) -> Catalog {
        let col = |n: &str| ColumnInfo { name: n.into(), type_name: "int".into(), ..Default::default() };
        let orders = Table {
            name: "orders".into(),
            columns: vec![col("id"), col("user_id")],
            primary_key: vec!["id".into()],
            foreign_keys: vec![ForeignKey { name: "orders_user".into(), columns: vec!["user_id".into()], references: TableRef::new(None, "users"), ref_columns: vec!["id".into()] }],
            indexes: vec![Index { name: "orders_pkey".into(), columns: vec!["id".into()], unique: true }],
            row_estimate: Some(4200),
            ..Default::default()
        };
        let users = Table { name: "users".into(), columns: vec![col("id")], primary_key: vec!["id".into()], ..Default::default() };
        let view = Table { name: "big_orders".into(), kind: TableKind::View, columns: vec![col("id")], ..Default::default() };
        Catalog {
            database: "app".into(),
            search_path: vec![schemas[0].into()],
            schemas: schemas
                .iter()
                .map(|s| Schema { name: (*s).into(), tables: vec![orders.clone(), users.clone(), view.clone()], sequences: vec!["orders_id_seq".into()], ..Default::default() })
                .collect(),
        }
    }

    /// Two connections: a Postgres one open on `app` (also listing `other`), a SQLite one idle.
    fn forest(schemas: &[&str]) -> Forest {
        let mut pg = ConnEntry::new("pg", "Prod", "postgres", "u@h/app", false, "app");
        pg.status = ConnStatus::Open;
        pg.databases = Load::Ready(vec!["app".into(), "other".into()]);
        pg.dbs.insert("app".into(), DbState::Ready { catalog: Arc::new(catalog(schemas)), refreshing: false });
        let lite = ConnEntry::new("lite", "Local", "sqlite", "~/x.db", true, "/x.db");
        Forest { conns: vec![pg, lite] }
    }

    fn keys(rows: &[TreeRow]) -> Vec<String> {
        rows.iter().map(|r| r.key.replace(SEP, "/")).collect()
    }

    #[test]
    fn every_connection_is_a_root_and_expanding_walks_down() {
        let f = forest(&["main"]);
        let mut st = TreeState::default();
        assert_eq!(keys(&st.rows(&f, None)), ["c/pg", "c/lite"], "collapsed: just the connections");

        st.expand(conn_key("pg"));
        let rows = st.rows(&f, Some(("pg", "app")));
        assert_eq!(keys(&rows), ["c/pg", "d/pg/app", "d/pg/other", "c/lite"]);
        assert!(matches!(&rows[0].node, Node::Conn { active: true, .. }));
        assert!(matches!(&rows[1].node, Node::Database { default: true, active: true, .. }));
        assert!(matches!(&rows[2].node, Node::Database { default: false, active: false, .. }));

        st.expand(db_key("pg", "app"));
        st.on_catalog("pg", "app", f.catalog("pg", "app").unwrap());
        st.expand(key(&["t", "pg", "app", "main", "orders"]));
        let rows = st.rows(&f, None);
        assert_eq!(
            keys(&rows),
            [
                "c/pg",
                "d/pg/app",
                "g/pg/app/main/tables",
                "t/pg/app/main/orders",
                "t/pg/app/main/orders/col/id",
                "t/pg/app/main/orders/col/user_id",
                "t/pg/app/main/orders/ix",
                "t/pg/app/main/orders/fk",
                "t/pg/app/main/users",
                "g/pg/app/main/views",
                "g/pg/app/main/sequences",
                "d/pg/other",
                "c/lite",
            ],
            "one schema: no schema level; empty routines hidden"
        );
        let cols: Vec<(String, bool, bool)> = rows
            .iter()
            .filter_map(|r| match &r.node {
                Node::Column { column, pk, fk } => Some((column.name.clone(), *pk, *fk)),
                _ => None,
            })
            .collect();
        assert_eq!(cols, [("id".into(), true, false), ("user_id".into(), false, true)]);
        let orders = rows.iter().find(|r| r.key.ends_with("orders")).unwrap();
        assert_eq!(orders.depth, 3);
        assert!(matches!(&orders.node, Node::Table { table, rows: Some(4200), .. } if table == &TableRef::new(None, "orders")));

        st.expand(key(&["t", "pg", "app", "main", "orders", "fk"]));
        let fk = st.rows(&f, None).into_iter().find(|r| matches!(r.node, Node::ForeignKey { .. })).unwrap();
        assert!(matches!(&fk.node, Node::ForeignKey { name, target, .. } if name == "orders_user" && target == "users(id)"));
    }

    #[test]
    fn unloaded_nodes_say_why_and_offer_a_retry() {
        let mut f = forest(&["main"]);
        let mut st = TreeState::default();
        st.expand(conn_key("lite"));
        st.expand(db_key("pg", "other"));
        st.expand(conn_key("pg"));
        let rows = st.rows(&f, None);
        let other = rows.iter().find(|r| r.key == key(&["m", &db_key("pg", "other")])).unwrap();
        assert!(matches!(&other.node, Node::Message { retry: Some((c, Some(d))), .. } if c == "pg" && d == "other"));
        let lite = rows.last().unwrap();
        assert!(matches!(&lite.node, Node::Message { retry: Some((c, None)), error: false, .. } if c == "lite"));

        f.conn_mut("lite").unwrap().status = ConnStatus::Failed("no such file".into());
        f.conn_mut("pg").unwrap().dbs.insert("other".into(), DbState::Connecting);
        let rows = st.rows(&f, None);
        assert!(matches!(&rows.last().unwrap().node, Node::Message { error: true, text, .. } if text == "no such file"));
        assert!(rows.iter().any(|r| matches!(&r.node, Node::Message { busy: true, .. })));
        assert!(rows.iter().any(|r| matches!(&r.node, Node::Database { loading: true, .. })));

        // A SQLite file has no database level.
        let lite = f.conn_mut("lite").unwrap();
        lite.status = ConnStatus::Open;
        lite.dbs.insert("/x.db".into(), DbState::Ready { catalog: Arc::new(catalog(&["main"])), refreshing: false });
        let rows = st.rows(&f, None);
        let i = rows.iter().position(|r| r.key == conn_key("lite")).unwrap();
        assert_eq!(rows[i + 1].key.replace(SEP, "/"), "g/lite//x.db/main/tables");
        assert_eq!(rows[i + 1].depth, 1);
    }

    #[test]
    fn schemas_nest_and_qualify_outside_the_search_path() {
        let f = forest(&["public", "audit"]);
        let mut st = TreeState::default();
        st.expand(conn_key("pg"));
        st.expand(db_key("pg", "app"));
        st.on_catalog("pg", "app", f.catalog("pg", "app").unwrap());
        st.toggle(&key(&["s", "pg", "app", "audit"]));
        st.toggle(&key(&["g", "pg", "app", "audit", "tables"]));
        let rows = st.rows(&f, None);
        assert!(matches!(&rows[2].node, Node::Schema { name, default: true, .. } if name == "public"));
        let audit_orders = rows.iter().find(|r| r.key == key(&["t", "pg", "app", "audit", "orders"])).unwrap();
        assert_eq!(audit_orders.depth, 4);
        assert!(matches!(&audit_orders.node, Node::Table { table, .. } if table.schema.as_deref() == Some("audit")));
        // A second catalog of the same scope doesn't re-open what the user closed.
        st.toggle(&key(&["s", "pg", "app", "public"]));
        st.on_catalog("pg", "app", f.catalog("pg", "app").unwrap());
        assert!(!st.expanded.contains(&key(&["s", "pg", "app", "public"])));
        assert_eq!(rows_estimate(999), "999 rows");
        assert_eq!(rows_estimate(4200), "~4.2k rows");
        assert_eq!(rows_estimate(3_500_000), "~3.5M rows");
    }

    #[test]
    fn find_keeps_the_path_to_matches_marks_them_and_opens_it() {
        let f = forest(&["public", "audit"]);
        let mut st = TreeState { find: Some("USER".into()), ..Default::default() };
        let rows = st.rows(&f, None);
        assert_eq!(
            keys(&rows),
            ["c/pg", "d/pg/app", "s/pg/app/public", "g/pg/app/public/tables", "t/pg/app/public/users", "s/pg/app/audit", "g/pg/app/audit/tables", "t/pg/app/audit/users"],
            "collapsed nodes open to show matches; the idle connection doesn't match"
        );
        let marked: Vec<(&str, Option<Vec<Range<usize>>>)> = rows.iter().map(|r| (r.node.name(), r.hits.clone())).collect();
        assert_eq!(marked[0], ("Prod", None), "an ancestor shown for what is below it");
        assert_eq!(marked[4], ("users", Some(vec![Range { start: 0, end: 4 }])));
        assert!(st.expanded.is_empty(), "finding opens nothing for real");
        st.find = Some("loc".into());
        assert_eq!(keys(&st.rows(&f, None)), ["c/lite"], "connections match by label");
        st.find = Some("seq".into());
        assert!(keys(&st.rows(&f, None)).contains(&"q/pg/app/public/orders_id_seq".to_owned()));
        st.find = Some("othr".into());
        let rows = st.rows(&f, None);
        assert_eq!(keys(&rows), ["c/pg", "d/pg/other"], "a database matches by name, fuzzily");
        assert_eq!(rows[1].hits, Some(vec![0..3, 4..5]));
        st.find = Some("zzz".into());
        assert!(st.rows(&f, None).is_empty());
        st.find = Some(String::new());
        assert_eq!(st.rows(&f, None).len(), 2, "an empty query is the whole tree");
        assert!(st.rows(&f, None).iter().all(|r| r.hits.is_none()));
    }

    #[test]
    fn arrows_move_expand_and_climb() {
        let f = forest(&["main"]);
        let mut st = TreeState::default();
        st.expand(conn_key("pg"));
        let rows = st.rows(&f, None);
        let k = |i: usize| rows[i].key.clone();
        let cmd = |c: Cmd| Some(Nav::Cmd(c));
        assert_eq!(nav(&rows, None, NavKey::Down, 10), Some(Nav::Focus(0)));
        assert_eq!(nav(&rows, None, NavKey::Up, 10), Some(Nav::Focus(3)));
        assert_eq!(nav(&rows, Some(&k(0)), NavKey::Down, 10), Some(Nav::Focus(1)));
        assert_eq!(nav(&rows, Some(&k(0)), NavKey::Up, 10), Some(Nav::Focus(0)), "stays at the top");
        assert_eq!(nav(&rows, Some(&k(3)), NavKey::Down, 10), Some(Nav::Focus(3)), "stays at the bottom");
        // → on an open node goes to its first child; on a closed one expands it.
        assert_eq!(nav(&rows, Some(&k(0)), NavKey::Right, 10), Some(Nav::Focus(1)));
        assert_eq!(nav(&rows, Some(&k(1)), NavKey::Right, 10), cmd(Cmd::Expand(k(1))));
        // ← on an open node collapses; on a leaf / closed node goes to the parent.
        assert_eq!(nav(&rows, Some(&k(0)), NavKey::Left, 10), cmd(Cmd::Collapse(k(0))));
        assert_eq!(nav(&rows, Some(&k(2)), NavKey::Left, 10), Some(Nav::Focus(0)));
        assert_eq!(nav(&rows, Some(&k(3)), NavKey::Left, 10), None, "a closed root has no parent");
        assert_eq!(nav(&rows, Some(&k(1)), NavKey::Space, 10), cmd(Cmd::Expand(k(1))));
        assert_eq!(nav(&rows, Some(&k(0)), NavKey::Space, 10), cmd(Cmd::Collapse(k(0))));
        assert_eq!(nav(&rows, Some(&k(2)), NavKey::Enter, 10), cmd(Cmd::Activate(k(2))));
        assert_eq!(nav(&rows, Some(&k(0)), NavKey::PageDown, 2), Some(Nav::Focus(2)));
        assert_eq!(nav(&rows, Some(&k(1)), NavKey::End, 2), Some(Nav::Focus(3)));
        assert_eq!(nav(&rows, Some("gone"), NavKey::Down, 2), Some(Nav::Focus(0)), "a hidden focus restarts at the top");
        assert_eq!(NavKey::parse("pagedown"), Some(NavKey::PageDown));
        assert_eq!(NavKey::parse("a"), None);
    }

    const NONE: Mods = Mods { cmd: false, shift: false };
    const SHIFT: Mods = Mods { cmd: false, shift: true };
    const CMD: Mods = Mods { cmd: true, shift: false };

    /// The selection as row indexes, and the focused row's.
    fn sel(st: &TreeState, rows: &[TreeRow]) -> (Vec<usize>, Option<usize>) {
        let picked = rows.iter().enumerate().filter(|(_, r)| st.is_selected(&r.key)).map(|(i, _)| i).collect();
        (picked, position(rows, st.focused.as_deref()))
    }

    #[test]
    fn shift_arrows_and_clicks_select_ranges_cmd_toggles() {
        let f = forest(&["main"]);
        let mut st = TreeState::default();
        st.expand(conn_key("pg"));
        st.expand(db_key("pg", "app"));
        st.on_catalog("pg", "app", f.catalog("pg", "app").unwrap());
        let rows = st.rows(&f, None);
        assert!(rows.len() >= 6);
        // c/pg, d/pg/app, g/tables, t/orders, t/users, g/views, …
        assert!(st.click(&rows, &rows[1].key, NONE), "a plain click");
        assert_eq!(st.key(&rows, "down", None, SHIFT, 10), Some(Cmd::Moved));
        st.key(&rows, "down", None, SHIFT, 10);
        assert_eq!(sel(&st, &rows), (vec![1, 2, 3], Some(3)), "⇧↓ grows the range from the anchor");
        st.key(&rows, "up", None, SHIFT, 10);
        assert_eq!(sel(&st, &rows), (vec![1, 2], Some(2)), "and ⇧↑ shrinks it");
        st.key(&rows, "home", None, SHIFT, 10);
        assert_eq!(sel(&st, &rows), (vec![0, 1], Some(0)), "past the anchor it turns round");
        assert!(!st.click(&rows, &rows[4].key, SHIFT));
        assert_eq!(sel(&st, &rows), (vec![1, 2, 3, 4], Some(4)), "⇧-click: from the anchor");
        st.click(&rows, &rows[2].key, CMD);
        assert_eq!(sel(&st, &rows), (vec![1, 3, 4], Some(2)), "⌘-click toggles one out");
        st.click(&rows, &rows[0].key, CMD);
        assert_eq!(sel(&st, &rows).0, [0, 1, 3, 4]);
        assert_eq!(st.key(&rows, "c", Some("c"), CMD, 10), Some(Cmd::Copy(vec!["Prod".into(), "app".into(), "orders".into(), "users".into()])));
        st.key(&rows, "escape", None, NONE, 10);
        assert_eq!(sel(&st, &rows), (vec![0], Some(0)), "Esc: back to the focused row alone");
        st.key(&rows, "down", None, NONE, 10);
        assert_eq!(sel(&st, &rows), (vec![1], Some(1)), "a plain arrow moves a single selection");
        st.key(&rows, "a", Some("a"), CMD, 10);
        assert_eq!(sel(&st, &rows).0.len(), rows.len(), "⌘A");
        // A right-click inside the selection keeps it; outside, it replaces it.
        st.context_click(&rows[3].key);
        assert_eq!(sel(&st, &rows).0.len(), rows.len());
        st.focus_key(&rows[0].key);
        st.context_click(&rows[2].key);
        assert_eq!(sel(&st, &rows), (vec![2], Some(2)));
        assert_eq!(st.key(&rows, "enter", None, NONE, 10), Some(Cmd::Activate(rows[2].key.clone())));
        assert_eq!(st.key(&rows, "x", Some("x"), Mods { cmd: false, shift: false }, 10), Some(Cmd::FindStarted));
        assert_eq!(st.find.as_deref(), Some("x"));
    }

    #[test]
    fn find_walks_the_matches_and_reveals_where_it_ends() {
        let f = forest(&["public", "audit"]);
        let mut st = TreeState::default();
        let active = None;
        assert_eq!(st.key(&st.rows(&f, active), "o", Some("o"), NONE, 10), Some(Cmd::FindStarted));
        assert!(st.find_key(&f, active, "r", Some("r"), NONE));
        st.focus_first_match(&f, active);
        let rows = st.rows(&f, active);
        let name = |st: &TreeState, rows: &[TreeRow]| position(rows, st.focused.as_deref()).map(|i| rows[i].key.replace(SEP, "/"));
        assert_eq!(name(&st, &rows).as_deref(), Some("t/pg/app/public/orders"), "the first match");
        assert!(st.find_key(&f, active, "down", None, NONE));
        assert_eq!(name(&st, &rows).as_deref(), Some("t/pg/app/public/big_orders"));
        assert!(st.find_key(&f, active, "up", None, NONE));
        assert!(st.find_key(&f, active, "up", None, NONE));
        assert_eq!(name(&st, &rows).as_deref(), Some("d/pg/other"), "↑ from the first wraps to the last (\"other\" matches fuzzily)");
        assert!(st.find_key(&f, active, "up", None, NONE));
        assert_eq!(name(&st, &rows).as_deref(), Some("q/pg/app/audit/orders_id_seq"));
        assert!(st.find_key(&f, active, "backspace", None, NONE));
        assert_eq!(st.find.as_deref(), Some("o"));
        assert!(!st.find_key(&f, active, "left", None, NONE), "other keys aren't find's");
        assert!(st.find_key(&f, active, "enter", None, NONE));
        assert_eq!(st.find, None);
        // Closed, the tree shows the focused row: its ancestors were opened.
        let rows = st.rows(&f, active);
        assert_eq!(name(&st, &rows).as_deref(), Some("q/pg/app/audit/orders_id_seq"));
        for k in ["c/pg", "d/pg/app", "s/pg/app/audit", "g/pg/app/audit/sequences"] {
            assert!(st.expanded.contains(&k.replace('/', &SEP.to_string())), "{k} opened");
        }
        assert!(!st.find_key(&f, active, "down", None, NONE), "find is closed");
        assert_eq!(next_match(&[], None, true), None);
    }
}
