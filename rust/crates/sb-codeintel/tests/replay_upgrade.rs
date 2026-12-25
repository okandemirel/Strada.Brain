//! `initialize` on older knowledge databases against cases recorded from the original
//! (`fixtures/sb-codeintel/W3-CI2/upgrade.ts`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_sqlite::Db;

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn upgrade(sql: &str) -> Value {
    let dir = TempDir::new().unwrap();
    let path = dir.join("k.db");
    let old = sb_sqlite::open_database(&path).unwrap();
    old.execute_batch(sql).unwrap();
    old.close().unwrap();

    let thrown = {
        let path = path.clone();
        sb_rt::run(async move {
            let store = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), &path).unwrap();
            let thrown = store
                .initialize()
                .and_then(|()| store.initialize())
                .map_or_else(|e| Value::from(e.to_string().as_str()), |()| Value::Null);
            store.close().unwrap();
            thrown
        })
        .unwrap()
    };

    let db = sb_sqlite::open_database(&path).unwrap();
    let rows = |sql: &str| sb_sqlite::all(&db, sql, &[]).unwrap();
    let schema = rows("SELECT type, name, sql FROM sqlite_master ORDER BY name");
    let has: Vec<String> = schema
        .iter()
        .filter(|row| row.get("type") == Some(&Value::from("table")))
        .filter_map(|row| row.get("name")?.as_str().map(|n| n.to_string_lossy()))
        .collect();
    let tables = [
        "framework_snapshots",
        "framework_metadata",
        "framework_source_metadata",
        "framework_live_source",
        "framework_project_source",
    ]
    .into_iter()
    .filter(|t| has.iter().any(|h| h == t))
    .map(|t| {
        let found = rows(&format!("SELECT * FROM {t} ORDER BY rowid"));
        let masked = found.into_iter().map(|row| {
            Value::Object(
                row.iter()
                    .map(|(k, v)| {
                        let v = match v {
                            Value::Number(n) if *n > 1.5e12 => Value::from("$NOW"),
                            other => other.clone(),
                        };
                        (k.clone(), v)
                    })
                    .collect(),
            )
        });
        list([Value::from(t), list(masked)])
    });
    let tables: Vec<Value> = tables.collect();
    object([
        ("thrown", thrown),
        ("schema", list(schema.iter().cloned().map(Value::Object))),
        ("tables", list(tables)),
    ])
}

#[test]
fn older_databases_upgrade_as_recorded() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-codeintel/W3-CI2/upgrade.json");
    assert_replay(&fixture, |case| {
        let sql = case.input.get("sql").and_then(Value::as_str).unwrap();
        Outcome::ok(upgrade(&sql.to_string_lossy()))
    });
}
