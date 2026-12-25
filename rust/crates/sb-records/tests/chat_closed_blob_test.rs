//! `closed` kept in a blob: the original hands on the bytes, which are no state's name.

mod common;

use common::TempDir;
use sb_records::tasks::chat_work_store::ChatWorkStore;
use sb_sqlite::Db;

#[test]
fn a_closed_value_in_a_blob_is_present_and_equals_no_state() {
    let dir = TempDir::new();
    let path = format!("{}/chat.db", dir.path());
    let db = Db::spawn().expect("database thread");
    let connection = db.open(&path).expect("open");
    let store = ChatWorkStore::new(db.clone(), connection.clone()).expect("store");
    // "refused", and nothing at all.
    for (root, blob) in [("a", "x'72656675736564'"), ("b", "x''")] {
        let sql = format!("INSERT INTO chat_lineage (root, closed) VALUES ('{root}', {blob})");
        db.with(&connection, move |c| sb_sqlite::exec(c, &sql))
            .expect("insert");
        assert_eq!(store.read(root).expect("read").closed, Some(String::new()));
    }
}
