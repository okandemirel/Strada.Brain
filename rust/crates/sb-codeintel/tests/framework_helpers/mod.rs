//! What the framework store, knowledge and multi-project tests share.

#![allow(clippy::unwrap_used, dead_code)]

use sb_codeintel::intelligence::framework::framework_knowledge_store::{
    FrameworkKnowledgeStore, snapshot_from_json,
};
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::JsString;
use sb_js::json::Value;
use sb_sqlite::Db;

/// An initialized store at `path`.
pub fn open_store(path: &str) -> FrameworkKnowledgeStore {
    let store = FrameworkKnowledgeStore::new(Db::spawn().unwrap(), path).unwrap();
    store.initialize().unwrap();
    store
}

/// `join(dir, name)`: the platform's own separators, as the original's tests build paths.
pub fn under(dir: &sb_replay::TempDir, name: &str) -> String {
    sb_js::path::join(&[&dir.path(), name])
}

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn strings(texts: &[&str]) -> Vec<JsString> {
    texts.iter().map(|t| js(t)).collect()
}

pub fn lookup<'a>(map: &'a NameMap, key: &str) -> Option<&'a Vec<JsString>> {
    map.iter().find(|(k, _)| *k == js(key)).map(|(_, v)| v)
}

/// `raw.exec(sql)` on a second connection.
pub fn raw_exec(db_path: &str, sql: &str) {
    let c = sb_sqlite::open_database(db_path).unwrap();
    sb_sqlite::exec(&c, sql).unwrap();
}

fn query(db_path: &str, sql: &str, params: &[Value]) -> Vec<sb_js::json::Object> {
    let c = sb_sqlite::open_existing_database(db_path, false).unwrap();
    sb_sqlite::all(&c, sql, params).unwrap()
}

pub fn count_snapshots(db_path: &str, source_path: Option<&str>) -> usize {
    match source_path {
        None => query(db_path, "SELECT * FROM framework_snapshots", &[]).len(),
        Some(path) => query(
            db_path,
            "SELECT * FROM framework_snapshots WHERE source_path = ?",
            &[Value::from(path)],
        )
        .len(),
    }
}

/// `getStoredPackageIds`.
pub fn stored_package_ids(db_path: &str) -> Vec<String> {
    query(
        db_path,
        "SELECT DISTINCT package_id FROM framework_snapshots",
        &[],
    )
    .iter()
    .map(|row| text(row.get("package_id")))
    .collect()
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap().to_string_lossy()
}

fn snapshot_by_offset(
    db_path: &str,
    package_id: &str,
    offset: f64,
    source_path: Option<&str>,
) -> Option<FrameworkApiSnapshot> {
    let package = Value::from(package_id);
    let rows = match source_path {
        None => query(
            db_path,
            "SELECT * FROM framework_snapshots WHERE package_id = ? ORDER BY extracted_at DESC LIMIT 1 OFFSET ?",
            &[package, Value::from(offset)],
        ),
        Some(path) => query(
            db_path,
            "SELECT * FROM framework_snapshots WHERE package_id = ? AND source_path = ? ORDER BY extracted_at DESC LIMIT 1 OFFSET ?",
            &[package, Value::from(path), Value::from(offset)],
        ),
    };
    rows.first().map(|row| snapshot_from_json(row).unwrap())
}

/// `getPreviousSnapshot`.
pub fn previous_snapshot(
    store: &FrameworkKnowledgeStore,
    db_path: &str,
    package_id: &str,
    source_path: Option<&str>,
) -> Option<FrameworkApiSnapshot> {
    let live = store.get_live_source_path(package_id).unwrap();
    snapshot_by_offset(db_path, package_id, 1.0, source_path.or(live.as_deref()))
}

/// `getLiveSnapshot`.
pub fn live_snapshot(
    store: &FrameworkKnowledgeStore,
    db_path: &str,
    package_id: &str,
) -> Option<FrameworkApiSnapshot> {
    let path = store.get_live_source_path(package_id).unwrap()?;
    snapshot_by_offset(db_path, package_id, 0.0, Some(&path))
        .filter(|snapshot| snapshot.source_origin == "local")
}

/// `getProjectLiveSourcePath`.
pub fn project_live_source_path(
    db_path: &str,
    project_id: &str,
    package_id: &str,
) -> Option<String> {
    let own = |project: &str| {
        query(
            db_path,
            "SELECT source_path FROM framework_project_source
             WHERE project_id = ? AND package_id = ? AND source_origin = 'local'
             ORDER BY updated_at DESC LIMIT 1",
            &[Value::from(project), Value::from(package_id)],
        )
        .first()
        .map(|row| text(row.get("source_path")))
    };
    if let Some(path) = own(project_id) {
        return Some(path);
    }
    if project_id == UNATTRIBUTED_PROJECT_ID {
        return None;
    }
    let has_own_opinion = !query(
        db_path,
        "SELECT 1 AS present FROM framework_project_source WHERE project_id = ? AND package_id = ? LIMIT 1",
        &[Value::from(project_id), Value::from(package_id)],
    )
    .is_empty();
    if has_own_opinion {
        return None;
    }
    own(UNATTRIBUTED_PROJECT_ID)
}
