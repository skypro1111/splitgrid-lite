//! Copy formats for a block of cells: TSV (what ⌘C writes), CSV, JSON, SQL INSERT and a Markdown
//! table. A block is the given rows (model indices, in display order) × the given columns; a
//! multi-range selection copies the union of its rows × the union of its columns.

use sql_core::{Column, Dialect, TableRef, Value};

/// What a format reads: the columns and a cell lookup by model (row, col). `None` is a new
/// row's DEFAULT cell.
pub struct Block<'a, F: Fn(usize, usize) -> Option<&'a Value>> {
    pub columns: &'a [Column],
    pub rows: &'a [usize],
    pub cols: &'a [usize],
    pub cell: F,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Tsv,
    TsvHeaders,
    Csv,
    Json,
    SqlInsert,
    Markdown,
}

impl<'a, F: Fn(usize, usize) -> Option<&'a Value>> Block<'a, F> {
    fn names(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.cols.iter().map(|&c| self.columns.get(c).map_or("", |c| c.name.as_str()))
    }

    pub fn format(&self, f: Format, table: Option<&TableRef>, dialect: Dialect) -> String {
        match f {
            Format::Tsv => self.tsv(false),
            Format::TsvHeaders => self.tsv(true),
            Format::Csv => self.csv(),
            Format::Json => self.json(),
            Format::SqlInsert => self.sql_insert(table, dialect),
            Format::Markdown => self.markdown(),
        }
    }

    /// Spreadsheet TSV: fields with tabs, newlines or quotes are quoted; NULL is an empty field.
    pub fn tsv(&self, headers: bool) -> String {
        let mut lines = Vec::with_capacity(self.rows.len() + 1);
        if headers {
            lines.push(self.names().map(tsv_field).collect::<Vec<_>>().join("\t"));
        }
        for &r in self.rows {
            lines.push(self.cols.iter().map(|&c| (self.cell)(r, c).filter(|v| !v.is_null()).map(|v| tsv_field(&v.display())).unwrap_or_default()).collect::<Vec<_>>().join("\t"));
        }
        lines.join("\n")
    }

    /// RFC 4180 with a header line; NULL is an empty field.
    pub fn csv(&self) -> String {
        let mut out = self.names().map(csv_field).collect::<Vec<_>>().join(",");
        for &r in self.rows {
            out.push_str("\r\n");
            out.push_str(&self.cols.iter().map(|&c| (self.cell)(r, c).filter(|v| !v.is_null()).map(|v| csv_field(&v.display())).unwrap_or_default()).collect::<Vec<_>>().join(","));
        }
        out
    }

    /// An array of objects in column order, one per line; numbers and JSON stay typed.
    pub fn json(&self) -> String {
        let keys: Vec<String> = self.names().map(|n| serde_json::Value::String(n.to_owned()).to_string()).collect();
        let rows: Vec<String> = self
            .rows
            .iter()
            .map(|&r| {
                let fields: Vec<String> = self.cols.iter().zip(&keys).map(|(&c, k)| format!("{k}: {}", json_value((self.cell)(r, c)))).collect();
                format!("  {{{}}}", fields.join(", "))
            })
            .collect();
        if rows.is_empty() { "[]".into() } else { format!("[\n{}\n]", rows.join(",\n")) }
    }

    /// One INSERT per row into the source table (or `result`); a DEFAULT cell stays DEFAULT.
    pub fn sql_insert(&self, table: Option<&TableRef>, d: Dialect) -> String {
        let table = table.map_or_else(|| "result".to_owned(), |t| sql_lang::qualified(t, d));
        let cols = self.names().map(|n| sql_lang::quote_ident(n, d)).collect::<Vec<_>>().join(", ");
        self.rows
            .iter()
            .map(|&r| {
                let vals = self.cols.iter().map(|&c| (self.cell)(r, c).map_or_else(|| "DEFAULT".to_owned(), |v| sql_lang::literal(v, d))).collect::<Vec<_>>().join(", ");
                format!("INSERT INTO {table} ({cols}) VALUES ({vals});")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A GitHub table; numeric columns right-aligned, pipes escaped, newlines as `<br>`.
    pub fn markdown(&self) -> String {
        let numeric: Vec<bool> = self.cols.iter().map(|&c| self.columns.get(c).is_some_and(|c| super::model::Kind::of(&c.type_name).is_numeric())).collect();
        let mut out = format!("| {} |\n", self.names().map(md_field).collect::<Vec<_>>().join(" | "));
        out.push_str(&format!("|{}|", numeric.iter().map(|&n| if n { " ---: " } else { " --- " }).collect::<Vec<_>>().join("|")));
        for &r in self.rows {
            let fields: Vec<String> = self.cols.iter().map(|&c| (self.cell)(r, c).map_or_else(|| "DEFAULT".to_owned(), |v| md_field(&v.display()))).collect();
            out.push_str(&format!("\n| {} |", fields.join(" | ")));
        }
        out
    }
}

pub fn tsv_field(s: &str) -> String {
    if s.contains(['\t', '\n', '\r', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '\n', '\r', '"']) || s.starts_with(' ') || s.ends_with(' ') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

fn md_field(s: &str) -> String {
    s.replace('\\', "\\\\").replace('|', "\\|").replace("\r\n", "<br>").replace(['\n', '\r'], "<br>")
}

fn json_value(v: Option<&Value>) -> String {
    use serde_json::Value as J;
    let j = match v {
        None | Some(Value::Null) => J::Null,
        Some(Value::Bool(b)) => J::Bool(*b),
        Some(Value::Int(i)) => J::from(*i),
        Some(Value::Float(f)) => serde_json::Number::from_f64(*f).map_or(J::Null, J::Number),
        // As the server wrote it (1.50 stays 1.50) when it is a JSON number at all.
        Some(Value::Decimal(s)) if s.parse::<serde_json::Number>().is_ok() => return s.clone(),
        Some(Value::Json(j)) => j.clone(),
        Some(v) => J::String(v.display()),
    };
    j.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str) -> Column {
        Column { name: name.into(), type_name: ty.into(), origin: None }
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    struct Data {
        columns: Vec<Column>,
        rows: Vec<Vec<Option<Value>>>,
    }

    fn data() -> Data {
        Data {
            columns: vec![col("id", "int4"), col("name", "text"), col("meta", "jsonb")],
            rows: vec![
                vec![Some(Value::Int(1)), Some(t("say \"hi\", there")), Some(Value::Json(serde_json::json!({"a": [1]})))],
                vec![Some(Value::Int(2)), Some(Value::Null), Some(t("x|y\nz"))],
                vec![None, Some(t("new")), Some(Value::Null)],
            ],
        }
    }

    fn fmt(d: &Data, rows: &[usize], cols: &[usize], f: Format) -> String {
        let b = Block { columns: &d.columns, rows, cols, cell: |r: usize, c: usize| d.rows.get(r)?.get(c)?.as_ref() };
        b.format(f, Some(&TableRef::new(Some("public"), "users")), Dialect::Postgres)
    }

    #[test]
    fn tsv_quotes_and_blanks_nulls() {
        let d = data();
        assert_eq!(fmt(&d, &[0, 1], &[0, 1], Format::Tsv), "1\tsay \"hi\", there\n2\t".replace("say \"hi\", there", "\"say \"\"hi\"\", there\""));
        assert_eq!(fmt(&d, &[1], &[1, 0], Format::TsvHeaders), "name\tid\n\t2", "columns in the given order");
    }

    #[test]
    fn csv_has_a_header_and_rfc_quoting() {
        let d = data();
        assert_eq!(fmt(&d, &[0, 1], &[0, 1], Format::Csv), "id,name\r\n1,\"say \"\"hi\"\", there\"\r\n2,");
    }

    #[test]
    fn json_keeps_types_and_column_order() {
        let d = data();
        assert_eq!(fmt(&d, &[0, 2], &[1, 0, 2], Format::Json), "[\n  {\"name\": \"say \\\"hi\\\", there\", \"id\": 1, \"meta\": {\"a\":[1]}},\n  {\"name\": \"new\", \"id\": null, \"meta\": null}\n]");
        assert_eq!(fmt(&d, &[], &[0], Format::Json), "[]");
        assert_eq!(json_value(Some(&Value::Decimal("1.50".into()))), "1.50");
        assert_eq!(json_value(Some(&Value::Decimal("NaN".into()))), "\"NaN\"");
        assert_eq!(json_value(Some(&Value::Float(f64::INFINITY))), "null");
    }

    #[test]
    fn sql_insert_per_row_with_defaults() {
        let d = data();
        assert_eq!(
            fmt(&d, &[1, 2], &[0, 1], Format::SqlInsert),
            "INSERT INTO public.users (id, name) VALUES (2, NULL);\nINSERT INTO public.users (id, name) VALUES (DEFAULT, 'new');"
        );
        let b = Block { columns: &d.columns, rows: &[0], cols: &[0], cell: |r: usize, c: usize| d.rows.get(r)?.get(c)?.as_ref() };
        assert_eq!(b.sql_insert(None, Dialect::Sqlite), "INSERT INTO result (id) VALUES (1);");
    }

    #[test]
    fn markdown_escapes_and_aligns_numbers() {
        let d = data();
        assert_eq!(fmt(&d, &[1], &[0, 2], Format::Markdown), "| id | meta |\n| ---: | --- |\n| 2 | x\\|y<br>z |");
        assert_eq!(fmt(&d, &[2], &[0, 2], Format::Markdown), "| id | meta |\n| ---: | --- |\n| DEFAULT | NULL |");
    }
}
