//! The cases of `src/agents/write-judge.test.ts` that need the chat work store and the task
//! storage.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_records::tasks::chat_work_store::{ChatWorkStore, Outcome};
use sb_records::tasks::task_storage::TaskStorage;
use sb_sqlite::Db;
use sb_verify::agents::write_judge::TrustKind;

use support::{Stores, js, run, task};

const KIND: TrustKind = TrustKind::UnkeptDelete;

fn store() -> ChatWorkStore {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    ChatWorkStore::new(db, handle).unwrap()
}

fn used(store: &ChatWorkStore, task: &str, yes: bool) {
    store
        .r#use(Some(task), "/p", "u", KIND, yes, &["a.txt".to_owned()])
        .unwrap();
}

fn earned(store: &ChatWorkStore) -> f64 {
    store.streak("/p", "u", KIND).unwrap()
}

fn completed(store: &ChatWorkStore, task: &str) {
    used(store, task, true);
    store.settle(task, Outcome::Completed).unwrap();
}

#[test]
fn counts_a_yes_when_its_task_completes_and_not_before() {
    run(async {
        let store = store();
        used(&store, "t1", true);
        assert_eq!(earned(&store), 0.0);
        completed(&store, "t2");
        assert_eq!(earned(&store), 1.0);
        // t1 never ends: its yes stays uncounted.
        assert_eq!(earned(&store), 1.0);
    });
}

#[test]
fn does_not_count_a_yes_given_before_a_no_in_the_same_task() {
    run(async {
        let store = store();
        used(&store, "t1", true);
        store.forget("/p", "u", KIND).unwrap(); // the no
        store.settle("t1", Outcome::Completed).unwrap();
        assert_eq!(earned(&store), 0.0);
    });
}

#[test]
fn still_reports_what_trust_approved_before_a_no_of_another_task() {
    run(async {
        let store = store();
        used(&store, "t1", false);
        store.forget("/p", "u", KIND).unwrap();
        let line = store.settle("t1", Outcome::Completed).unwrap().unwrap();
        assert!(line.contains("Approved without asking"));
    });
}

#[test]
fn starts_again_when_a_task_that_used_the_trust_fails_or_its_change_is_undone() {
    run(async {
        let store = store();
        completed(&store, "t1");
        used(&store, "t2", false);
        store.settle("t2", Outcome::Failed).unwrap();
        assert_eq!(earned(&store), 0.0);

        completed(&store, "t3");
        let files = ["a.txt".to_owned()];
        store.forget_undone("/other", &files).unwrap();
        assert_eq!(earned(&store), 1.0);
        store.forget_undone("/p", &files).unwrap();
        assert_eq!(earned(&store), 0.0);
    });
}

#[test]
fn opens_a_task_database_from_before_it_rows_and_all() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            chat_id: "c".to_owned(),
            status: TaskStatus::Executing,
            created_at: 1.0,
            updated_at: 1.0,
            ..task("old")
        });
        stores.storage.close().unwrap();
        // As the database was before the confirmation had tables of its own.
        for table in [
            "chat_task",
            "chat_lineage",
            "chat_trust",
            "chat_task_use",
            "chat_trust_path",
        ] {
            stores.sql("tasks.db", &format!("DROP TABLE {table}"));
        }

        let storage = TaskStorage::new(stores.db.clone(), stores.dir.join("tasks.db"));
        storage.initialize().unwrap();
        assert_eq!(
            storage.update_result("old", &js("done")).unwrap(),
            js("done")
        );
        assert_eq!(
            storage.load("old").unwrap().unwrap().result,
            Some(js("done"))
        );
        storage.close().unwrap();
    });
}
