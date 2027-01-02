//! W12-CAMP1 (F238.3): a task row keeps an attachment name with a lone surrogate as the original
//! writes it, and reads it back.

#![allow(clippy::unwrap_used)]

mod common;
mod rec2_common;

use std::path::PathBuf;

use rec2_common::tasks::task;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_js::json::{self, Value};
use sb_records::tasks::task_storage::TaskStorage;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/names.json")
}

#[test]
fn a_name_with_a_lone_surrogate_is_stored_as_the_original_stores_it() {
    let cases = sb_replay::load(&fixture()).unwrap();
    let dir = sb_replay::TempDir::new().unwrap();
    let path = format!("{}/tasks.db", dir.path());
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage =
        TaskStorage::new(db, path.clone()).with_strada_home(format!("{}/home", dir.path()));
    storage.initialize().unwrap();
    let mut stored = 0;
    for (i, case) in cases.iter().enumerate() {
        let sb_replay::Outcome::Ok(expected) = &case.expect else {
            panic!("{}", case.name)
        };
        if case.op.as_str() == "stored" {
            let name = case.input.get("name").unwrap();
            let mut value = json::parse(
                r#"{"id":"","chatId":"chat-1","channelType":"cli","title":"t","status":"pending","prompt":"p","createdAt":1,"updatedAt":1}"#,
            )
            .unwrap();
            let Value::Object(fields) = &mut value else {
                unreachable!()
            };
            let id = format!("task_{i}");
            fields.insert("id", id.as_str());
            let mut saved = task(&value);
            saved.attachments = Some(vec![Attachment {
                r#type: AttachmentType::Document,
                name: name.as_str().unwrap().clone(),
                url: Some("https://example.invalid/x".to_owned()),
                data: None,
                mime_type: None,
                size: None,
            }]);
            storage.save(&saved).unwrap();
            let connection = sb_sqlite::open_database(&path).unwrap();
            let rows = sb_sqlite::all(
                &connection,
                "SELECT attachments_json FROM tasks WHERE id = ?",
                &[Value::from(id.as_str())],
            )
            .unwrap();
            assert_eq!(
                rows[0].get("attachments_json"),
                Some(expected),
                "{}",
                case.name
            );
            let loaded = storage.load(&id).unwrap().unwrap();
            let back = loaded.attachments.unwrap().remove(0).name;
            assert_eq!(Value::String(back), *name, "{}", case.name);
            stored += 1;
        }
    }
    assert_eq!(stored, 6);
}
