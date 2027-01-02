//! W12-NULL1, checker: the arguments of a tool call that are no object, kept and read back,
//! replayed against the original's store (`fixtures/sb-agent/W12-NULL1/checker/stored.ts`).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;

use sb_contracts::learning::types::{Observation, ObservationType};
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::{Outcome, TempDir, first_difference, object};
use sb_sqlite::Db;

/// What is in the row, and what is read back of it.
fn stored(input: Value) -> Value {
    let dir = TempDir::new().unwrap();
    let (path, home) = (dir.join("learning.db"), dir.join("home"));
    sb_rt::run(async move {
        let db = Db::spawn().unwrap();
        let store = LearningStorage::with_strada_home(db, path, home);
        store.initialize().unwrap();
        store
            .record_observation(Observation {
                id: "obs-1".into(),
                r#type: ObservationType::Success,
                session_id: "s".into(),
                chat_id: None,
                tool_name: Some("shell_exec".to_owned()),
                input: Some(input),
                output: Some("ran".into()),
                success: Some(true),
                error_details: None,
                correction: None,
                feedback: None,
                timestamp: 1.0,
                processed: false,
                trajectory_id: None,
            })
            .unwrap();
        store.flush().unwrap();
        let back = store.get_unprocessed_observations(Some(10.0)).unwrap();
        let back = back
            .into_iter()
            .map(|seen| {
                seen.input
                    .unwrap_or_else(|| object([("$js", "undefined".into())]))
            })
            .collect();
        let (db, handle) = store.get_database().unwrap();
        let rows = db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT input FROM observations", &[])
            })
            .unwrap();
        let mut out = Object::new();
        out.insert("row", rows[0].get("input").cloned().unwrap());
        out.insert("back", Value::Array(back));
        store.close().unwrap();
        Value::Object(out)
    })
    .unwrap()
}

#[test]
fn arguments_that_are_no_object_are_kept_as_the_model_sent_them() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/checker/stored.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    assert_eq!(cases.len(), 11);
    for case in &cases {
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: {:?}", case.name, case.expect);
        };
        let got = stored(case.input.clone());
        assert_eq!(first_difference(expected, &got), None, "{}", case.name);
    }
}
