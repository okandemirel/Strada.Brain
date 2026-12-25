//! The batch writer's timer: every 5000 ms what is buffered is written, and a write that fails
//! is Node's `uncaughtException`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;

#[path = "common/records.rs"]
#[allow(dead_code)]
mod records;

fn observation(id: &str, kind: &str) -> sb_contracts::learning::types::Observation {
    records::observation(
        &json::parse(&format!(
            r#"{{"id":"{id}","type":"{kind}","sessionId":"s","toolName":"t","input":{{}},
            "output":"o","success":true,"timestamp":1,"processed":false}}"#
        ))
        .unwrap(),
    )
}

fn rows(storage: &LearningStorage) -> usize {
    let (db, handle) = storage.get_database().unwrap();
    db.with(&handle, |c| {
        sb_sqlite::all(c, "SELECT id FROM observations", &[])
    })
    .unwrap()
    .len()
}

#[test]
fn the_buffers_are_written_every_five_seconds_and_a_failed_write_is_uncaught() {
    let thrown: Rc<RefCell<Vec<String>>> = Rc::default();
    let hooks = sb_rt::Hooks {
        uncaught: Box::new({
            let thrown = thrown.clone();
            move |t| thrown.borrow_mut().push(t.0.clone())
        }),
        ..Default::default()
    };
    let seen = thrown.clone();
    sb_rt::run_with(hooks, async move {
        sb_rt::use_virtual_time();
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage = LearningStorage::with_strada_home(db, dir.join("t.db"), dir.join("home"));
        storage.initialize().unwrap();
        storage
            .record_observation(observation("o1", "error"))
            .unwrap();
        sb_rt::sleep(4999.0).await;
        assert_eq!(rows(&storage), 0);
        sb_rt::sleep(1.0).await;
        assert_eq!(rows(&storage), 1);
        assert!(seen.borrow().is_empty());

        // A type that the table's CHECK refuses.
        storage
            .record_observation(observation("o2", "approval"))
            .unwrap();
        sb_rt::sleep(5000.0).await;
        assert_eq!(rows(&storage), 1);
        assert_eq!(seen.borrow().len(), 1);
        assert!(seen.borrow()[0].contains("CHECK constraint failed"));
        // The timer stops with the storage; the close cannot write the row either.
        let _ = storage.close();
        sb_rt::sleep(20_000.0).await;
        assert_eq!(seen.borrow().len(), 1);
    })
    .unwrap();
}
