//! F3-DIFF 5: a new play-through verdict on a loaded milestone replaces the stored one,
//! scenarios included.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::campaign_status::*;
use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, StoredCampaign,
};
use sb_acceptance::campaign::playthrough_verdict::{
    PLAYTHROUGH_VERDICT_REL, read_playthrough_verdict,
};
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_sqlite::Db;

const NOW: f64 = 1_800_000_000_000.0;

fn text(value: &Value, key: &str) -> String {
    value.get(key).unwrap().as_str().unwrap().to_string_lossy()
}

fn status(campaign: &StoredCampaign) -> String {
    let snapshot = build_campaign_status(
        campaign,
        &BuildCampaignStatusOptions {
            max_milestone_attempts: 3.0,
            milestone_time_box_ms: 3_600_000.0,
            get_task: &|_| None,
            list_tasks: &|_| Vec::new(),
            scope_gate: None,
        },
    );
    format_campaign_status(&snapshot, Some(NOW)).to_string_lossy()
}

#[test]
fn a_new_verdict_replaces_the_stored_scenarios_as_the_original_does() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-acceptance/F3-DIFF/scenario-cases.json"
    );
    let fixture = json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    let mut failed = Vec::new();
    for case in fixture.get("cases").unwrap().as_array().unwrap() {
        let name = text(case, "name");
        let input = case.get("in").unwrap();
        let expected = case.get("ok").unwrap();
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let db_path = format!("{}/campaigns.db", dir.path());
        let storage =
            CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap();
        // The column as the original wrote it.
        let handle = db.open(&db_path).unwrap();
        let stored = vec![Value::from(text(input, "stored").as_str())];
        db.with(&handle, move |c| {
            let sql = "INSERT INTO campaigns (id, chat_id, channel_type, user_id, conversation_id, \
                       project_root, state, idea_text, milestones_json, created_at, updated_at) \
                       VALUES ('c1', 'h', 'web', 'u', 'v', '/p', 'executing', 'a ferry game', ?, 1, 2)";
            sb_sqlite::run(c, sql, &stored)
        })
        .unwrap();

        let verdict = std::path::PathBuf::from(format!("{}/{PLAYTHROUGH_VERDICT_REL}", dir.path()));
        let folder = verdict.parent().unwrap();
        std::fs::create_dir_all(folder).unwrap();
        for frame in ["frame_00000.png", "frame_00001.png"] {
            std::fs::write(folder.join(frame), "x").unwrap();
        }
        let file = input.get("file").unwrap();
        if let Some(body) = file.as_str() {
            std::fs::write(&verdict, body.to_string_lossy()).unwrap();
        }

        let mut loaded = storage.get("c1").unwrap().unwrap();
        let before = status(&loaded);
        if file != &Value::Bool(false) {
            let measured =
                read_playthrough_verdict(&dir.path(), 0.0, PLAYTHROUGH_VERDICT_REL, None, NOW);
            loaded.campaign.milestones[0].evidence.playthrough_verdict = Some(measured.evidence);
        }
        let held = status(&loaded);
        storage.save(&loaded).unwrap();
        let handle = db.open(&db_path).unwrap();
        let saved = db
            .with(&handle, |c| {
                sb_sqlite::get(c, "SELECT milestones_json AS j FROM campaigns", &[])
            })
            .unwrap()
            .unwrap();
        let reread = status(&storage.get("c1").unwrap().unwrap());
        for (what, got) in [("before", before), ("held", held), ("reread", reread)] {
            if got != text(expected, what) {
                failed.push(format!("{name}: {what}\n{got}\n{}", text(expected, what)));
            }
        }
        let saved = text(&Value::Object(saved), "j");
        if saved != text(expected, "saved") {
            failed.push(format!(
                "{name}: saved\n{saved}\n{}",
                text(expected, "saved")
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n---\n"));
}
