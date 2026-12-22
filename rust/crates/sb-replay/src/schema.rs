//! The schema differ: the shape and content of a SQLite file, in the form
//! `crates/sb-replay/node/schema.mjs` gives it. Two dumps are compared with
//! [`crate::first_difference`]. The caller runs the statements, so that this crate links no
//! database; read both files of a comparison with the same library, because `table_info` is
//! what the reader makes of the stored text.

use sb_js::json::{Object, Value};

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
        for (i, column) in info.iter().enumerate() {
            let column = quoted(&text(column, "name"));
            columns.push(format!("typeof({column}) AS t{i}"));
            columns.push(format!("quote({column}) AS q{i}"));
            columns.push(format!("hex({column}) AS h{i}"));
            order.push(format!("q{i}"));
        }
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
    Ok(Value::Object(out))
}
