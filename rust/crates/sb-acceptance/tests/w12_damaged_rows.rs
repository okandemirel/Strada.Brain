//! W12-CAMP1 (F308.1): a damaged `milestones_json`, read, changed and saved, against the text the
//! original's storage leaves (`record-damaged.ts`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_acceptance::campaign::campaign_storage::codec::decode_milestone;
use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::model::{CampaignMilestone, MilestoneStatus};
use sb_js::json::{self, Value};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/damaged.json")
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

#[test]
fn a_damaged_ladder_is_saved_as_the_original_saves_it() {
    let dir = sb_replay::TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let cases = sb_replay::load(&fixture()).unwrap();
    assert_eq!(cases.len(), 108);
    let mut wrong = Vec::new();
    for (n, case) in cases.iter().enumerate() {
        let sb_replay::Outcome::Ok(expected) = &case.expect else {
            panic!("{}", case.name)
        };
        let stored = case.input.get("stored").unwrap().as_str().unwrap().clone();
        let path = format!("{}/damaged-{n}.db", dir.path());
        let storage =
            CampaignStorage::new(db.clone(), &path, CampaignStorageOptions::default()).unwrap();
        let connection = sb_sqlite::open_database(&path).unwrap();
        sb_sqlite::run(
            &connection,
            "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, \
             milestones_json, current_milestone, draft_attempts, created_at, updated_at) \
             VALUES ('c1', 'chat', 'cli', 'u', '/p', 'running', ?, 0, 0, 1, 1)",
            &[Value::String(stored.clone())],
        )
        .unwrap();
        let mut campaign = storage.get("c1").unwrap().unwrap();
        apply(&mut campaign.milestones, &case.input);
        storage.save(&campaign).unwrap();
        let rows = sb_sqlite::all(
            &connection,
            "SELECT milestones_json FROM campaigns WHERE id = 'c1'",
            &[],
        )
        .unwrap();
        let now = rows[0].get("milestones_json").unwrap();
        if now != expected {
            wrong.push(format!(
                "{}\n  port     {}\n  original {}",
                case.name,
                text(now),
                text(expected)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The case's steps. The original assigns nothing to an entry that is not an object.
fn apply(list: &mut Vec<CampaignMilestone>, input: &Value) {
    let stored = json::parse_js(input.get("stored").unwrap().as_str().unwrap()).unwrap();
    let mut rows: Vec<bool> = stored
        .as_array()
        .unwrap()
        .iter()
        .map(|item| matches!(item, Value::Object(_)))
        .collect();
    for op in input.get("ops").and_then(Value::as_array).unwrap() {
        let op = op.as_array().unwrap();
        let at = op.get(1).and_then(Value::as_number).unwrap_or_default() as usize;
        let word = || op.get(2).and_then(Value::as_str).unwrap().clone();
        let row = rows.get(at) == Some(&true);
        match text(&op[0]).as_str() {
            "status" if row => {
                list[at].status = MilestoneStatus::parse(&word().to_string_lossy()).unwrap();
            }
            "title" if row => list[at].spec.title = word(),
            "excerpt" if row => list[at].evidence.result_excerpt = Some(word()),
            "task" if row => list[at].evidence.task_id = Some(word().to_string_lossy()),
            "insert" => {
                let added = decode_milestone(
                    &json::parse(
                        r#"{"id":"mcov1","title":"T mcov1","prompt":"p mcov1","status":"pending","attempts":0}"#,
                    )
                    .unwrap(),
                );
                let at = at.min(list.len());
                list.insert(at, added);
                rows.insert(at, true);
            }
            "drop" => {
                if at < list.len() {
                    list.remove(at);
                    rows.remove(at);
                }
            }
            "reverse" => {
                list.reverse();
                rows.reverse();
            }
            _ => {}
        }
    }
}
