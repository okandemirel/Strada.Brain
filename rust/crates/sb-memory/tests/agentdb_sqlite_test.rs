//! `memory/unified/agentdb-sqlite.test.ts`. Where the original mocks the driver, the same
//! behaviour is reached on a real database.

#![allow(clippy::unwrap_used)]

use sb_contracts::memory::memory_interface::{MemoryEntryBase, MemoryEntryBody, MemoryImportance};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, UnifiedMemoryEntry, UnifiedState,
};
use sb_js::json::{self, Object, Value};
use sb_memory::memory::unified::agentdb_sqlite::*;
use sb_sqlite::{Db, Handle};

const NOW: f64 = 1_700_000_000_000.0;

fn entry(id: &str) -> UnifiedMemoryEntry {
    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: id.to_owned(),
            content: format!("content for {id}").as_str().into(),
            created_at: NOW,
            last_accessed_at: Some(NOW),
            access_count: 0.0,
            tags: vec!["test".into()],
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: Some("default".to_owned()),
            user_id: None,
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier: MemoryTier::from("ephemeral"),
            expires_at: None,
            importance_score: 0.5,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: Some(0.0),
            version: Some(1.0),
        },
        body: MemoryEntryBody::Other(Some("note".to_owned())),
    }
}

fn dir() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sb-mem-sqlite-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn context() -> AgentDbSqliteContext {
    AgentDbSqliteContext::new(Db::spawn().unwrap(), dir().to_str().unwrap())
}

fn opened() -> (AgentDbSqliteContext, Handle) {
    let ctx = context();
    init_sqlite(&ctx).unwrap();
    let handle = ctx.connection().unwrap();
    (ctx, handle)
}

fn exec(ctx: &AgentDbSqliteContext, handle: &Handle, sql: &'static str) {
    ctx.db
        .with(handle, move |c| sb_sqlite::exec(c, sql))
        .unwrap();
}

fn rows(ctx: &AgentDbSqliteContext, handle: &Handle, sql: &'static str) -> Vec<Object> {
    ctx.db
        .with(handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap()
}

fn put(ctx: &AgentDbSqliteContext, id: &str, entry: UnifiedMemoryEntry) {
    ctx.entries.borrow_mut().set(id, entry_ref(entry));
}

fn assert_close(original: &[f64], places: i32) {
    let restored = buffer_to_embedding(&embedding_to_buffer(original));
    assert_eq!(restored.len(), original.len());
    let limit = 10f64.powi(-places) / 2.0;
    for (a, b) in original.iter().zip(&restored) {
        assert!((a - b).abs() < limit, "{a} {b}");
    }
}

#[test]
fn should_round_trip_a_float32_vector_through_buffer_serialization() {
    let original = [0.1, 0.2, 0.3, 0.4, 0.5];
    assert_eq!(embedding_to_buffer(&original).len(), original.len() * 4);
    assert_close(&original, 5);
}

#[test]
fn should_handle_empty_vectors() {
    let buf = embedding_to_buffer(&[]);
    assert!(buf.is_empty());
    assert!(buffer_to_embedding(&buf).is_empty());
}

#[test]
fn should_handle_negative_values() {
    assert_close(&[-1.0, -0.5, 0.0, 0.5, 1.0], 5);
}

#[test]
fn should_preserve_high_dimensional_vectors() {
    let original: Vec<f64> = (0..1536).map(|i| f64::from(i).sin()).collect();
    assert_close(&original, 4);
}

#[test]
fn should_set_sqlite_db_on_context_after_successful_init() {
    let (ctx, _) = opened();
    assert!(!ctx.sqlite_init_failed.get());
}

#[test]
fn should_execute_the_schema_sql() {
    let (ctx, handle) = opened();
    let names: Vec<String> = rows(&ctx, &handle, "SELECT name FROM sqlite_master")
        .iter()
        .filter_map(|r| r.get("name")?.as_str().map(|s| s.to_string_lossy()))
        .collect();
    for name in ["memories", "migration_markers", "idx_memories_key"] {
        assert!(names.iter().any(|n| n == name), "{name}");
    }
}

#[test]
fn should_prepare_all_expected_statements() {
    let (ctx, _) = opened();
    for name in [
        "upsertMemory",
        "upsertDecayState",
        "getAllMemories",
        "deleteMemory",
        "getMigrationMarker",
        "setMigrationMarker",
    ] {
        assert!(ctx.statement(name).is_some(), "{name}");
    }
}

#[test]
fn should_fall_back_to_in_memory_db_when_file_based_fails() {
    let file = dir().join("not-a-directory");
    std::fs::write(&file, b"x").unwrap();
    let ctx = AgentDbSqliteContext::new(Db::spawn().unwrap(), file.to_str().unwrap());
    init_sqlite(&ctx).unwrap();
    assert!(ctx.connection().is_some());
    assert!(!ctx.sqlite_init_failed.get());
    assert_eq!(ctx.sqlite_volatile.get(), Some(true));
}

#[test]
fn records_a_failed_integrity_verdict_on_the_context_instead_of_discarding_it() {
    let path = dir();
    let file = path.join("memory.db");
    let db = Db::spawn().unwrap();
    let handle = db.open(file.to_str().unwrap()).unwrap();
    let page = db
        .with(&handle, |c| {
            sb_sqlite::exec(
                c,
                "CREATE TABLE junk(a TEXT); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200) INSERT INTO junk SELECT hex(zeroblob(100)) FROM n;",
            )?;
            sb_sqlite::get(c, "SELECT MAX(pageno) AS p FROM dbstat WHERE name = 'junk'", &[])
                .or_else(|_| sb_sqlite::get(c, "SELECT page_count AS p FROM pragma_page_count()", &[]))
        })
        .unwrap()
        .and_then(|r| r.get("p").and_then(Value::as_number))
        .unwrap() as usize;
    db.close(&handle).unwrap();
    let mut bytes = std::fs::read(&file).unwrap();
    let size = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
    bytes[(page - 1) * size..page * size].fill(0xAB);
    std::fs::write(&file, bytes).unwrap();

    let ctx = AgentDbSqliteContext::new(db, path.to_str().unwrap());
    init_sqlite(&ctx).unwrap();
    assert!(ctx.connection().is_some());
    assert!(!ctx.sqlite_init_failed.get());
    assert_eq!(ctx.sqlite_integrity_failed.get(), Some(true));
}

#[test]
fn records_a_passed_integrity_verdict_as_not_failed() {
    let (ctx, _) = opened();
    assert_eq!(ctx.sqlite_integrity_failed.get(), Some(false));
}

#[test]
fn should_set_sqlite_init_failed_when_both_file_and_memory_fail() {
    let ctx = context();
    fail_next_opens(2);
    init_sqlite(&ctx).unwrap();
    assert!(ctx.connection().is_none());
    assert!(ctx.sqlite_init_failed.get());
}

#[test]
fn should_close_the_database_and_clear_statements() {
    let (ctx, handle) = opened();
    close_sqlite(&ctx);
    let closed = ctx.db.with(&handle, |c| sb_sqlite::exec(c, "SELECT 1"));
    assert!(closed.is_err());
    assert!(ctx.connection().is_none());
    assert!(ctx.sqlite_statements.borrow().is_empty());
}

#[test]
fn should_handle_close_errors_gracefully() {
    let (ctx, handle) = opened();
    ctx.db.close(&handle).unwrap();
    close_sqlite(&ctx);
    assert!(ctx.connection().is_none());
}

#[test]
fn should_be_safe_to_call_when_sqlite_db_is_null() {
    close_sqlite(&context());
}

#[test]
fn should_do_nothing_when_sqlite_db_is_null() {
    persist_entry(&context(), &entry_ref(entry("e1"))).unwrap();
}

#[test]
fn should_do_nothing_when_upsert_memory_statement_is_missing() {
    let (ctx, handle) = opened();
    ctx.sqlite_statements.borrow_mut().clear();
    persist_entry(&ctx, &entry_ref(entry("e1"))).unwrap();
    assert!(rows(&ctx, &handle, "SELECT id FROM memories").is_empty());
}

#[test]
fn should_call_the_upsert_memory_statement_with_entry_data() {
    let (ctx, handle) = opened();
    persist_entry(&ctx, &entry_ref(entry("e1"))).unwrap();
    let found = rows(&ctx, &handle, "SELECT id FROM memories");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].get("id"), Some(&Value::from("e1")));
}

fn stored_embedding_type(embedding: Option<Vec<f64>>) -> Value {
    let (ctx, handle) = opened();
    let mut e = entry("e1");
    e.base.embedding = embedding;
    persist_entry(&ctx, &entry_ref(e)).unwrap();
    rows(&ctx, &handle, "SELECT typeof(embedding) AS t FROM memories")[0]
        .get("t")
        .cloned()
        .unwrap()
}

#[test]
fn should_serialize_embedding_to_buffer_when_present() {
    assert_eq!(
        stored_embedding_type(Some(vec![0.1, 0.2, 0.3])),
        Value::from("blob")
    );
}

#[test]
fn should_pass_null_for_embedding_when_not_present() {
    assert_eq!(stored_embedding_type(None), Value::from("null"));
}

#[test]
fn throws_when_statement_run_fails_so_callers_can_roll_back_in_memory_indexes() {
    let (ctx, handle) = opened();
    exec(&ctx, &handle, "DROP TABLE memories");
    let error = persist_entry(&ctx, &entry_ref(entry("e1"))).unwrap_err();
    assert!(error.message().contains("no such table"));
}

#[test]
fn persist_decayed_entries_should_do_nothing_when_sqlite_db_is_null() {
    persist_decayed_entries(&context(), &["e1".to_owned()]);
}

#[test]
fn should_write_only_the_score_and_decayed_at_of_the_given_entries_to_memory_decay() {
    let (ctx, handle) = opened();
    for (id, score, at) in [
        ("e1", 0.4, 1000.0),
        ("e2", 0.3, 1000.0),
        ("e3", 0.2, 2000.0),
    ] {
        let mut e = entry(id);
        e.state.importance_score = score;
        e.state.decayed_at = Some(at);
        put(&ctx, id, e);
    }
    persist_decayed_entries(&ctx, &["e1".to_owned(), "e3".to_owned()]);
    let found = rows(
        &ctx,
        &handle,
        "SELECT id, importance_score, decayed_at FROM memory_decay ORDER BY id",
    );
    let text = json::stringify(&Value::Array(
        found.into_iter().map(Value::Object).collect(),
    ))
    .unwrap();
    assert_eq!(
        text,
        r#"[{"id":"e1","importance_score":0.4,"decayed_at":1000},{"id":"e3","importance_score":0.2,"decayed_at":2000}]"#
    );
    assert!(rows(&ctx, &handle, "SELECT id FROM memories").is_empty());
}

#[test]
fn should_not_throw_when_transaction_fails() {
    let (ctx, handle) = opened();
    exec(&ctx, &handle, "DROP TABLE memory_decay");
    let mut e = entry("e1");
    e.state.decayed_at = Some(1.0);
    put(&ctx, "e1", e);
    persist_decayed_entries(&ctx, &["e1".to_owned()]);
}

#[test]
fn remove_persisted_entry_should_do_nothing_when_sqlite_db_is_null() {
    remove_persisted_entry(&context(), "e1");
}

#[test]
fn should_call_delete_memory_statement_with_the_entry_id() {
    let (ctx, handle) = opened();
    for id in ["e1", "e2"] {
        persist_entry(&ctx, &entry_ref(entry(id))).unwrap();
    }
    remove_persisted_entry(&ctx, "e1");
    let found = rows(&ctx, &handle, "SELECT id FROM memories");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].get("id"), Some(&Value::from("e2")));
}

#[test]
fn should_not_throw_when_deletion_fails() {
    let (ctx, handle) = opened();
    exec(&ctx, &handle, "DROP TABLE memories");
    remove_persisted_entry(&ctx, "e1");
}

#[test]
fn save_all_entries_should_do_nothing_when_sqlite_db_is_null() {
    save_all_entries(&context());
}

#[test]
fn should_persist_all_entries_in_a_single_transaction() {
    let (ctx, handle) = opened();
    for id in ["e1", "e2", "e3"] {
        put(&ctx, id, entry(id));
    }
    save_all_entries(&ctx);
    assert_eq!(rows(&ctx, &handle, "SELECT id FROM memories").len(), 3);
    // One transaction: a failing row leaves none.
    exec(
        &ctx,
        &handle,
        "DELETE FROM memories; CREATE TRIGGER no_e3 BEFORE INSERT ON memories WHEN NEW.id = 'e3' BEGIN SELECT RAISE(ABORT, 'no'); END;",
    );
    save_all_entries(&ctx);
    assert!(rows(&ctx, &handle, "SELECT id FROM memories").is_empty());
}

#[test]
fn load_should_do_nothing_when_sqlite_db_is_null() {
    let ctx = context();
    drop(load_entries_without_hnsw(&ctx));
    assert_eq!(ctx.entries.borrow().len(), 0);
}

fn insert(
    ctx: &AgentDbSqliteContext,
    handle: &Handle,
    id: &str,
    value: &str,
    embedding: Option<Vec<u8>>,
) {
    let (id, value) = (Value::from(id), Value::from(value));
    ctx.db
        .with(handle, move |c| {
            let meta = Value::from(r#"{"source":"test"}"#);
            let at = Value::Number(NOW);
            let kind = Value::from("note");
            sb_sqlite::run_bound(
                c,
                "INSERT INTO memories (id, key, value, metadata, embedding, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                &[
                    sb_sqlite::Param::Value(&id),
                    sb_sqlite::Param::Value(&kind),
                    sb_sqlite::Param::Value(&value),
                    sb_sqlite::Param::Value(&meta),
                    embedding.as_deref().map_or(sb_sqlite::Param::Value(&Value::Null), sb_sqlite::Param::Blob),
                    sb_sqlite::Param::Value(&at),
                    sb_sqlite::Param::Value(&at),
                ],
            )
        })
        .unwrap();
}

#[test]
fn should_load_rows_from_sqlite_into_entries_map() {
    let (ctx, handle) = opened();
    insert(
        &ctx,
        &handle,
        "row1",
        r#"{"type":"note","content":"hello world","tags":["tag1"],"importance":"high","archived":false,"tier":"ephemeral","accessCount":5,"hnswIndex":0,"version":1,"importanceScore":0.7,"chatId":"chat1"}"#,
        None,
    );
    drop(load_entries_without_hnsw(&ctx));
    let entries = ctx.entries.borrow();
    assert_eq!(entries.len(), 1);
    let entry = entries.get("row1").unwrap();
    assert_eq!(entry.borrow().base.content.to_string_lossy(), "hello world");
}

#[test]
fn should_skip_corrupted_rows_silently() {
    let (ctx, handle) = opened();
    insert(
        &ctx,
        &handle,
        "good",
        r#"{"type":"note","content":"ok"}"#,
        None,
    );
    insert(&ctx, &handle, "bad", "NOT VALID JSON{{{", None);
    drop(load_entries_without_hnsw(&ctx));
    let entries = ctx.entries.borrow();
    assert_eq!(entries.len(), 1);
    assert!(entries.has("good") && !entries.has("bad"));
}

#[test]
fn should_deserialize_embedding_from_buffer() {
    let (ctx, handle) = opened();
    insert(
        &ctx,
        &handle,
        "emb1",
        r#"{"type":"note","content":"with embedding"}"#,
        Some(embedding_to_buffer(&[0.1, 0.2, 0.3])),
    );
    drop(load_entries_without_hnsw(&ctx));
    let entry = ctx.entries.borrow().get("emb1").unwrap();
    assert_eq!(entry.borrow().base.embedding.as_ref().unwrap().len(), 3);
}

#[test]
fn should_serialize_entry_fields_into_statement_run_arguments() {
    let (ctx, handle) = opened();
    let mut e = entry("u1");
    e.base.content = "test content".into();
    let (_, sql) = ctx.statement("upsertMemory").unwrap();
    upsert_entry_row(&ctx, &handle, sql, &e).unwrap();
    let row = rows(
        &ctx,
        &handle,
        "SELECT id, key, value, metadata FROM memories",
    )
    .remove(0);
    assert_eq!(row.get("id"), Some(&Value::from("u1")));
    assert_eq!(row.get("key"), Some(&Value::from("note")));
    let value = match row.get("value") {
        Some(Value::String(s)) => json::parse_js(s).unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(value.get("content"), Some(&Value::from("test content")));
    assert!(row.get("metadata").and_then(Value::as_str).is_some());
}

#[test]
fn should_contain_create_table_for_memories() {
    assert!(MEMORY_SCHEMA_SQL.contains("CREATE TABLE IF NOT EXISTS memories"));
}

#[test]
fn should_contain_create_table_for_migration_markers() {
    assert!(MEMORY_SCHEMA_SQL.contains("CREATE TABLE IF NOT EXISTS migration_markers"));
}

#[test]
fn should_contain_indexes() {
    assert!(MEMORY_SCHEMA_SQL.contains("CREATE INDEX IF NOT EXISTS idx_memories_key"));
}
