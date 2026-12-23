//! The process id in the rows of a dump: a column that says it holds one, and a text that says
//! it is one. A number that only happens to be equal stays.

use sb_js::json::{Object, Value};

use super::effects;

/// Whether a column of this name holds process ids.
fn holds_pids(column: &str) -> bool {
    column.eq_ignore_ascii_case("pid")
        || column.ends_with("Pid")
        || column.to_ascii_lowercase().ends_with("_pid")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text
        .chars()
        .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
        .collect::<Option<_>>()?;
    Some(
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[high, low]| high * 16 + low)
            .collect(),
    )
}

fn text(row: &Object, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

/// Normalises one row (`t<i>`, `q<i>`, `h<i>` per column); true if it changed.
fn row_without_pid(row: &mut Object, pid_column: &[bool], pid: u32) -> bool {
    let mut changed = false;
    for (i, holds) in pid_column.iter().enumerate() {
        let (quoted, bytes) = (format!("q{i}"), format!("h{i}"));
        let Some(shown) = text(row, &quoted) else {
            continue;
        };
        let itself = [pid.to_string(), format!("{pid}.0"), format!("'{pid}'")];
        if *holds && itself.contains(&shown) {
            row.insert(quoted.as_str(), "<pid>");
            row.insert(bytes.as_str(), "<pid>");
            changed = true;
            continue;
        }
        let normal = effects::without_pid(shown.clone().into_bytes(), pid);
        if normal != shown.as_bytes() {
            row.insert(
                quoted.as_str(),
                String::from_utf8_lossy(&normal).into_owned(),
            );
            if let Some(stored) = text(row, &bytes).and_then(|h| unhex(&h)) {
                row.insert(bytes.as_str(), hex(&effects::without_pid(stored, pid)));
            }
            changed = true;
        }
    }
    changed
}

/// The order `schema::dump` asked SQLite for: every `q`, then every `h`, byte by byte.
fn order(row: &Value, columns: usize) -> Vec<String> {
    ["q", "h"]
        .into_iter()
        .flat_map(|part| (0..columns).map(move |i| format!("{part}{i}")))
        .map(|key| {
            row.as_object()
                .and_then(|row| text(row, &key))
                .unwrap_or_default()
        })
        .collect()
}

fn table_without_pid(table: &mut Object, pid: u32) {
    let pid_column: Vec<bool> = table
        .get("info")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|column| {
            column
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| holds_pids(&name.to_string_lossy()))
        })
        .collect();
    let Some(Value::Array(rows)) = table.get_mut("rows") else {
        return;
    };
    let mut changed = false;
    for row in rows.iter_mut() {
        if let Value::Object(row) = row {
            changed |= row_without_pid(row, &pid_column, pid);
        }
    }
    // Two runs have two pids, which may sort to either side of another row.
    if changed {
        rows.sort_by_cached_key(|row| order(row, pid_column.len()));
    }
}

pub(super) fn without_pid(dump: &mut Value, pid: u32) {
    let Value::Object(dump) = dump else { return };
    let Some(Value::Object(tables)) = dump.get_mut("tables") else {
        return;
    };
    let names: Vec<_> = tables.keys().cloned().collect();
    for name in names {
        if let Some(Value::Object(table)) = tables.get_mut(name) {
            table_without_pid(table, pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use sb_js::json;

    /// A dump of one table as `schema::dump` gives it: `pid` and `other`, in SQL's order.
    fn dump(rows: [(&str, &str); 2]) -> json::Value {
        let rows = rows.map(|(pid, other)| {
            format!(r#"{{"q0":"{pid}","h0":"{pid}","q1":"{other}","h1":"{other}"}}"#)
        });
        let text = format!(
            r#"{{"tables":{{"t":{{"info":[{{"name":"pid"}},{{"name":"other"}}],"rows":[{}]}}}}}}"#,
            rows.join(",")
        );
        json::parse(&text).unwrap()
    }

    #[test]
    fn only_a_column_that_holds_pids_is_normalised_and_the_rows_keep_one_order() {
        // The program's pid sorts before the other row's in one run and after it in the next;
        // a number equal to it elsewhere stays.
        let mut one = dump([("100", "100"), ("500", "b")]);
        let mut two = dump([("500", "b"), ("900", "100")]);
        super::without_pid(&mut one, 100);
        super::without_pid(&mut two, 900);
        assert_eq!(one, two);
        let shown = json::stringify(&one).unwrap();
        assert!(
            shown.contains(r#""q0":"<pid>","h0":"<pid>","q1":"100""#),
            "{shown}"
        );
    }
}
