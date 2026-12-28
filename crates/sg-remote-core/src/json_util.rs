use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// JavaScript's `String.prototype.trim` (Unicode whitespace and line terminators).
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim()
}

/// Formats a raw JSON string like `JSON.stringify(v, null, 2)` with sorted object keys
/// (matching `SplitGridKit`'s `JSONValue.pretty()`). Returns the input unchanged if it is not valid JSON.
#[uniffi::export]
pub fn pretty_json(raw: String) -> String {
    match serde_json::from_str::<Value>(&raw) {
        Ok(val) => format_json_value(&val, 0),
        Err(_) => raw,
    }
}

/// Canonical compact JSON with sorted object keys (used for stable signatures like `pending_signature`).
pub(crate) fn canonical_json(val: &Value) -> String {
    let sorted = sort_value(val);
    serde_json::to_string(&sorted).unwrap_or_default()
}

fn sort_value(val: &Value) -> Value {
    match val {
        Value::Array(arr) => Value::Array(arr.iter().map(sort_value).collect()),
        Value::Object(obj) => {
            let mut entries: Vec<(&String, &Value)> = obj.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = Map::with_capacity(entries.len());
            for (k, v) in entries {
                out.insert(k.clone(), sort_value(v));
            }
            Value::Object(out)
        }
        _ => val.clone(),
    }
}

fn format_json_value(val: &Value, indent: usize) -> String {
    let pad = "  ".repeat(indent + 1);
    let end = "  ".repeat(indent);
    match val {
        Value::Null => "null".to_string(),
        Value::Bool(b) => {
            if *b {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64()
                && (i as f64).abs() < 1e15
            {
                return i.to_string();
            }
            if let Some(u) = n.as_u64()
                && (u as f64) < 1e15
            {
                return u.to_string();
            }
            if let Some(f) = n.as_f64() {
                format_number(f)
            } else {
                n.to_string()
            }
        }
        Value::String(s) => quote_json_string(s),
        Value::Array(arr) => {
            if arr.is_empty() {
                return "[]".to_string();
            }
            let rows: Vec<String> = arr.iter().map(|v| format!("{pad}{}", format_json_value(v, indent + 1))).collect();
            format!("[\n{}\n{end}]", rows.join(",\n"))
        }
        Value::Object(obj) => {
            if obj.is_empty() {
                return "{}".to_string();
            }
            let mut keys: Vec<&String> = obj.keys().collect();
            keys.sort();
            let rows: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{pad}{}: {}", quote_json_string(k), format_json_value(&obj[k], indent + 1)))
                .collect();
            format!("{{\n{}\n{end}}}", rows.join(",\n"))
        }
    }
}

fn format_number(n: f64) -> String {
    if n.is_finite() && n == n.round() && n.abs() < 1e15 {
        return (n as i64).to_string();
    }
    n.to_string()
}

fn quote_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Serializes a sorted BTreeMap of JSON values compactly with keys in lexicographical order
/// (unaffected by `serde_json/preserve_order`).
pub(crate) fn encode_sorted_object(map: BTreeMap<&str, Value>) -> String {
    serde_json::to_string(&map).unwrap_or_default()
}

// ── Lenient decoding helpers (matching JSONValue.swift) ──────────────────────

pub(crate) fn get_str(obj: &Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

pub(crate) fn get_bool(obj: &Map<String, Value>, key: &str) -> Option<bool> {
    obj.get(key).and_then(Value::as_bool)
}

pub(crate) fn get_f64(obj: &Map<String, Value>, key: &str) -> Option<f64> {
    obj.get(key).and_then(Value::as_f64).filter(|v| v.is_finite())
}

pub(crate) fn get_i32(obj: &Map<String, Value>, key: &str) -> Option<i32> {
    let v = obj.get(key)?;
    if let Some(i) = v.as_i64() {
        return i32::try_from(i).ok();
    }
    if let Some(u) = v.as_u64() {
        return i32::try_from(u).ok();
    }
    None
}

pub(crate) fn lossy_list<T, F>(obj: &Map<String, Value>, key: &str, f: F) -> Vec<T>
where
    F: Fn(&Value) -> Option<T>,
{
    match obj.get(key).and_then(Value::as_array) {
        Some(arr) => arr.iter().filter_map(f).collect(),
        None => Vec::new(),
    }
}

pub(crate) fn lossy_list_opt<T, F>(obj: &Map<String, Value>, key: &str, f: F) -> Option<Vec<T>>
where
    F: Fn(&Value) -> Option<T>,
{
    let arr = obj.get(key).and_then(Value::as_array)?;
    Some(arr.iter().filter_map(f).collect())
}

pub(crate) fn strict_list_opt<T, F>(obj: &Map<String, Value>, key: &str, f: F) -> Option<Vec<T>>
where
    F: Fn(&Value) -> Option<T>,
{
    let arr = obj.get(key).and_then(Value::as_array)?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(f(item)?);
    }
    Some(out)
}
