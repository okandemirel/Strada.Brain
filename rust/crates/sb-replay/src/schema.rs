//! The schema differ: the shape and content of a SQLite file, in the form
//! `crates/sb-replay/node/schema.mjs` gives it. Two dumps are compared with
//! [`crate::first_difference`]. The caller runs the statements, so that this crate links no
//! database; read both files of a comparison with the same library, because `table_info` is
//! what the reader makes of the stored text.

use sb_js::json::{Object, Value};

use crate::{Difference, first_difference};

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn text(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

/// The dump of the database `query` runs on; `query` gives each row as an object.
pub fn dump<E>(mut query: impl FnMut(&str) -> Result<Vec<Value>, E>) -> Result<Value, E> {
    let master = query("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")?;
    let mut tables = Object::new();
    for entry in &master {
        if text(entry, "type") != "table" {
            continue;
        }
        let name = text(entry, "name");
        let table = quoted(&name);
        let info = query(&format!("PRAGMA table_info({table})"))?;
        let mut columns = Vec::new();
        let mut order = Vec::new();
        let mut bytes = Vec::new();
        for (i, column) in info.iter().enumerate() {
            let column = quoted(&text(column, "name"));
            columns.push(format!("typeof({column}) AS t{i}"));
            // `quote` and `hex` write a negative zero as `0.0`.
            columns.push(format!(
                "CASE WHEN typeof({column}) = 'real' AND {column} = 0 AND atan2({column}, -1) < 0 \
                 THEN '-0.0' ELSE quote({column}) END AS q{i}"
            ));
            columns.push(format!("hex({column}) AS h{i}"));
            order.push(format!("q{i}"));
            // `quote` stops at a NUL: rows alike up to there are told apart by their bytes.
            bytes.push(format!("h{i}"));
        }
        order.append(&mut bytes);
        let rows = query(&format!(
            "SELECT {} FROM {table} ORDER BY {}",
            columns.join(", "),
            order.join(", ")
        ))?;
        let mut shown = Object::new();
        shown.insert("info", info);
        shown.insert("rows", rows);
        tables.insert(name.as_str(), shown);
    }
    let mut out = Object::new();
    out.insert("master", master);
    out.insert("tables", tables);
    out.insert("journalMode", query("PRAGMA journal_mode")?);
    out.insert("userVersion", query("PRAGMA user_version")?);
    out.insert("applicationId", query("PRAGMA application_id")?);
    out.insert("pageSize", query("PRAGMA page_size")?);
    out.insert("autoVacuum", query("PRAGMA auto_vacuum")?);
    out.insert("encoding", query("PRAGMA encoding")?);
    Ok(Value::Object(out))
}

/// Every part of two dumps that differs: the definitions, each table by name, each setting.
/// A path reads `tables.<name>.rows[<i>]...`.
pub fn differences(expected: &Value, actual: &Value) -> Vec<Difference> {
    let part = |name: String, expected: Option<&Value>, actual: Option<&Value>| {
        let missing = Value::from("nothing");
        let mut found = first_difference(expected.unwrap_or(&missing), actual.unwrap_or(&missing))?;
        found.path = found.path.replacen('$', &name, 1);
        Some(found)
    };
    let tables = |dump: &Value| match dump.get("tables") {
        Some(Value::Object(tables)) => tables.iter().map(|(k, _)| k.to_string_lossy()).collect(),
        _ => Vec::new(),
    };
    let mut names: Vec<String> = tables(expected);
    for name in tables(actual) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let whole = [
        "master",
        "journalMode",
        "userVersion",
        "applicationId",
        "pageSize",
        "autoVacuum",
        "encoding",
    ];
    let mut out: Vec<Difference> = whole
        .into_iter()
        .filter_map(|key| part(key.to_owned(), expected.get(key), actual.get(key)))
        .collect();
    out.extend(names.iter().filter_map(|name| {
        let of = |dump: &Value| dump.get("tables").and_then(|t| t.get(name)).cloned();
        part(
            format!("tables.{name}"),
            of(expected).as_ref(),
            of(actual).as_ref(),
        )
    }));
    out
}
