//! Schema-aware completion in the console: the Code editor's completion popup, filled by `sql_lang::complete`
//! against the pane's catalog.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::Rope;
use sql_core::{Catalog, Dialect};
use sql_lang::CompletionKind;

use crate::code::editor::completion::{Completions, Item, ItemKind, Job, MAX_ITEMS, Provider};

/// What completion reads; the pane swaps the catalog in after (re)introspecting.
#[derive(Clone)]
pub struct Shared {
    pub catalog: Rc<RefCell<Arc<Catalog>>>,
    pub dialect: Rc<Cell<Dialect>>,
}

pub struct SqlCompletion(pub Shared);

fn kind(k: CompletionKind) -> ItemKind {
    match k {
        CompletionKind::Keyword => ItemKind::Keyword,
        CompletionKind::Schema => ItemKind::Schema,
        CompletionKind::Table => ItemKind::Table,
        CompletionKind::View => ItemKind::View,
        CompletionKind::Column => ItemKind::Column,
        CompletionKind::Function => ItemKind::Function,
        CompletionKind::Alias => ItemKind::Variable,
        CompletionKind::Join => ItemKind::Reference,
        CompletionKind::Snippet => ItemKind::Snippet,
    }
}

/// The completions at `offset` of `sql`, ranked by sql-lang (its order is kept), at most [`MAX_ITEMS`].
pub fn complete(sql: &str, offset: usize, dialect: Dialect, catalog: &Catalog) -> Completions {
    let res = sql_lang::complete(sql, offset, dialect, catalog);
    let items = res.items.into_iter().take(MAX_ITEMS).map(|c| Item { label: c.label, kind: kind(c.kind), detail: c.detail, insert: c.insert }).collect();
    Completions { replace: res.replace, items }
}

impl Provider for SqlCompletion {
    fn complete(&self, text: &Rope, offset: usize) -> Job {
        let (rope, catalog, dialect) = (text.clone(), self.0.catalog.borrow().clone(), self.0.dialect.get());
        Box::new(move || complete(&rope.to_string(), offset, dialect, &catalog))
    }
}

#[cfg(test)]
mod tests {
    use sql_core::{Catalog, ColumnInfo, Dialect, Schema, Table};

    use super::{ItemKind, complete};

    #[test]
    fn tables_and_columns_come_from_the_catalog() {
        let col = |n: &str| ColumnInfo { name: n.into(), type_name: "int".into(), ..Default::default() };
        let users = Table { name: "users".into(), columns: vec![col("id"), col("email")], ..Default::default() };
        let cat = Catalog { database: "app".into(), search_path: vec!["main".into()], schemas: vec![Schema { name: "main".into(), tables: vec![users], ..Default::default() }] };
        let sql = "select * from us";
        let c = complete(sql, sql.len(), Dialect::Sqlite, &cat);
        assert_eq!(c.replace, 14..16);
        assert!(c.items.iter().any(|i| i.label == "users" && i.kind == ItemKind::Table));
        let sql = "select u.em from users u";
        let c = complete(sql, 11, Dialect::Sqlite, &cat);
        assert!(c.items.iter().any(|i| i.label == "email" && i.kind == ItemKind::Column), "{:?}", c.items);
    }
}
