//! F3-DIFF 6: rows read from a database the original wrote are written, and hashed, with the
//! original's key order.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::campaign_storage::codec::{decode_green_input, decode_ledger};
use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, InputExtras, JudgementEntry,
};
use sb_acceptance::campaign::requirement_ledger::{
    GddRef, LedgerReadOptions, reown_ledger, reread_ledger,
};
use sb_acceptance::campaign::requirement_rows::OwnerCandidate;
use sb_acceptance::campaign::scope_types::{Judgement, RequirementLedger, RequirementStatus};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_sqlite::Db;

const GDD: &str = "# Harbour\n\n## Ferry\n- The ferry must dock in 30 seconds.\n- The lantern must \
                   light at night.\n\n## Scores\n- The score must reach 100.\n";

fn text(value: &Value, key: &str) -> JsString {
    value.get(key).unwrap().as_str().unwrap().clone()
}

fn change(name: &str, mut ledger: RequirementLedger) -> RequirementLedger {
    let milestones = [
        ("m1", "Build the Ferry section"),
        ("m2", "Build the Scores section"),
    ]
    .map(|(id, prompt)| OwnerCandidate {
        id: id.into(),
        covered_sections: None,
        prompt: Some(prompt.into()),
    });
    let options = LedgerReadOptions {
        at_ms: 9.0,
        max_rows: None,
        excluded: Vec::new(),
    };
    match name {
        "read" => ledger,
        "reowned" => reown_ledger(&ledger, &milestones, &options).unwrap(),
        "reread" | "reworded" => {
            let (sha, text) = if name == "reread" {
                ("b", GDD.to_owned())
            } else {
                ("c", GDD.replace("30 seconds", "40 seconds"))
            };
            let gdd = GddRef {
                gdd_sha256: sha.repeat(64),
                gdd_revision: 2.0,
            };
            reread_ledger(&ledger, &text.as_str().into(), &gdd, &milestones, &options)
                .unwrap()
                .ledger
        }
        _ => {
            let one = json::parse(
                r#"{"rows":[{"last":{"revision":"r1","atMs":8,"outcome":"pass","detail":"docked"},
                    "waiver":{"userId":"u","atMs":4,"reason":"later"}}]}"#,
            )
            .unwrap();
            let measured = decode_ledger(&one).rows.remove(0);
            for row in &mut ledger.rows {
                row.last.clone_from(&measured.last);
                row.status = RequirementStatus::Passing;
            }
            for row in &mut ledger.rows {
                row.waiver.clone_from(&measured.waiver);
            }
            ledger
        }
    }
}

#[test]
fn a_read_row_keeps_the_originals_key_order() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-acceptance/F3-DIFF/ledger-cases.json"
    );
    let fixture = json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut failed = Vec::new();
    for case in fixture.get("cases").unwrap().as_array().unwrap() {
        let name = text(case, "name").to_string_lossy();
        let expected = case.get("ok").unwrap();
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let db_path = format!("{}/campaigns.db", dir.path());
        let storage =
            CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap();
        let handle = db.open(&db_path).unwrap();
        let stored = vec![Value::String(text(case.get("in").unwrap(), "stored"))];
        db.with(&handle, move |c| {
            let sql = "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, \
                       state, requirements_json, created_at, updated_at) \
                       VALUES ('c1', 'h', 'web', 'u', '/p', 'executing', ?, 1, 2)";
            sb_sqlite::run(c, sql, &stored)
        })
        .unwrap();
        let column = |sql: &'static str| {
            let row = db
                .with(&handle, move |c| sb_sqlite::get(c, sql, &[]))
                .unwrap()
                .unwrap();
            text(&Value::Object(row), "j")
        };

        let mut campaign = storage.get("c1").unwrap().unwrap();
        let ledger = campaign.campaign.requirements.take().unwrap();
        let ledger = change(&text(case, "op").to_string_lossy(), ledger);
        let mut input = decode_green_input(
            &json::parse(
                r#"{"milestoneId":"m1","mode":"shadow","revision":"r2","compile":{"ran":true,"ok":true},
                    "tamper":[],"own":[],"regression":[],"results":{},"sources":[],"gates":{},
                    "proseFailure":false}"#,
            )
            .unwrap(),
        );
        input.own = ledger.rows.clone();
        campaign.campaign.requirements = Some(ledger);
        let judged = storage
            .append_judgement(&JudgementEntry {
                campaign_id: "c1".into(),
                attempt_key: "m1#1".into(),
                at_ms: 10.0,
                input,
                judgement: Judgement::Green {
                    basis: sb_acceptance::campaign::scope_types::GreenBasis::Proven,
                    caveats: Vec::new(),
                },
                unjudged: InputExtras::default(),
            })
            .unwrap();
        storage.save(&campaign).unwrap();

        let got = [
            (
                "input",
                column("SELECT input_json AS j FROM campaign_judgements"),
            ),
            ("sha256", JsString::from(judged.input_sha256.as_str())),
            (
                "saved",
                column("SELECT requirements_json AS j FROM campaigns"),
            ),
        ];
        for (what, got) in got {
            if got != text(expected, what) {
                failed.push(format!(
                    "{name}: {what}\n{}\n{}",
                    got.to_string_lossy(),
                    text(expected, what).to_string_lossy()
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n---\n"));
}
