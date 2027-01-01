//! F3-DIFF 6: rows read from a database the original wrote are written, and hashed, with the
//! original's key order.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::campaign_storage::codec::{decode_green_input, decode_ledger};
use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, InputExtras, JudgementEntry,
};
use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::requirement_ledger::{
    GddRef, LedgerReadOptions, reown_ledger, reread_ledger,
};
use sb_acceptance::campaign::requirement_rows::{AssignOptions, OwnerCandidate, assign_owners};
use sb_acceptance::campaign::review_findings::{
    ApplyOptions, ReviewFindings, ReviewWeakCheck, apply_review_findings,
};
use sb_acceptance::campaign::scope_report::{WaiverRequest, apply_waiver, carry_waivers};
use sb_acceptance::campaign::scope_types::{
    GreenBasis, Judgement, RequirementLedger, RequirementStatus, RowOutcome, RowResult, RowWaiver,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_sqlite::Db;

const GDD: &str = "# Harbour\n\n## Ferry\n- The ferry must dock in 30 seconds.\n- The lantern must \
                   light at night.\n\n## Scores\n- The score must reach 100.\n";

const STEPS_GDD: &str = "# Harbour\n\n## Ferry\n- The ferry must dock in 30 seconds.\n- The \
                         lantern must light at night.\n\n## Scores\n- The score must reach 100.\n\n\
                         A bell rings.\n";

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

/// The input, its hash and the saved ledger, after `change` on a campaign whose ledger the
/// original wrote as `stored`.
struct Played {
    input: JsString,
    sha256: JsString,
    saved: JsString,
}

fn play(stored: JsString, change: impl FnOnce(&mut Campaign)) -> Played {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let db_path = format!("{}/campaigns.db", dir.path());
    let storage =
        CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap();
    let handle = db.open(&db_path).unwrap();
    let stored = vec![Value::String(stored)];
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
    change(&mut campaign.campaign);
    let mut input = decode_green_input(
        &json::parse(
            r#"{"milestoneId":"m1","mode":"shadow","revision":"r2","compile":{"ran":true,"ok":true},
                "tamper":[],"own":[],"regression":[],"results":{},"sources":[],"gates":{},
                "proseFailure":false}"#,
        )
        .unwrap(),
    );
    input.own = campaign.campaign.requirements.clone().unwrap().rows;
    let judged = storage
        .append_judgement(&JudgementEntry {
            campaign_id: "c1".into(),
            attempt_key: "m1#1".into(),
            at_ms: 10.0,
            input,
            judgement: Judgement::Green {
                basis: GreenBasis::Proven,
                caveats: Vec::new(),
            },
            unjudged: InputExtras::default(),
        })
        .unwrap();
    storage.save(&campaign).unwrap();
    Played {
        input: column("SELECT input_json AS j FROM campaign_judgements"),
        sha256: judged.input_sha256.as_str().into(),
        saved: column("SELECT requirements_json AS j FROM campaigns"),
    }
}

/// Runs every case of a fixture and compares what the original recorded of it.
fn replay(fixture: &str, change: impl Fn(&str, &mut Campaign)) {
    let path = format!(
        "{}/../../fixtures/sb-acceptance/F3-DIFF/{fixture}",
        env!("CARGO_MANIFEST_DIR")
    );
    let fixture = json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    let mut failed = Vec::new();
    for case in fixture.get("cases").unwrap().as_array().unwrap() {
        let op = text(case, "op").to_string_lossy();
        let stored = text(case.get("in").unwrap(), "stored");
        let got = play(stored, |campaign| change(&op, campaign));
        let expected = case.get("ok").unwrap();
        for (what, got) in [
            ("input", got.input),
            ("saved", got.saved),
            ("sha256", got.sha256),
        ] {
            let Some(want) = expected.get(what).and_then(Value::as_str) else {
                continue;
            };
            if got != *want {
                failed.push(format!(
                    "{}: {what}\n{}\n{}",
                    text(case, "name").to_string_lossy(),
                    got.to_string_lossy(),
                    want.to_string_lossy()
                ));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} differ\n{}",
        failed.len(),
        failed.join("\n---\n")
    );
}

#[test]
fn a_read_row_keeps_the_originals_key_order() {
    replay("ledger-cases.json", |op, campaign| {
        let ledger = campaign.requirements.take().unwrap();
        campaign.requirements = Some(change(op, ledger));
    });
}

fn step(name: &str, campaign: &mut Campaign, read: &RequirementLedger, n: f64) {
    let at_ms = 10.0 + n;
    let milestones = [("m1", "Ferry"), ("m2", "Scores")].map(|(id, section)| OwnerCandidate {
        id: id.into(),
        covered_sections: Some(vec![section.into()]),
        prompt: None,
    });
    let mut options = LedgerReadOptions {
        at_ms,
        max_rows: None,
        excluded: Vec::new(),
    };
    let mut ledger = campaign.requirements.clone().unwrap();
    campaign.requirements = Some(match name {
        "waive" => {
            let request = WaiverRequest {
                target: ledger.rows[0].rid.as_str().into(),
                reason: "later".into(),
                user_id: "u".into(),
                at_ms,
            };
            apply_waiver(campaign, &request).unwrap();
            return;
        }
        "carry" => {
            let mut stored = read.clone();
            stored.rows.clone_from(&ledger.rows);
            for row in &mut stored.rows {
                row.status = RequirementStatus::Waived;
                row.waiver = Some(RowWaiver {
                    user_id: "w".into(),
                    at_ms,
                    reason: "kept".into(),
                });
            }
            carry_waivers(Some(&stored), campaign).unwrap();
            return;
        }
        "measure" => {
            for row in &mut ledger.rows {
                row.last = Some(RowResult {
                    revision: "r2".into(),
                    run_id: None,
                    at_ms,
                    outcome: RowOutcome::Pass,
                    detail: "ok".into(),
                    compiled_before: None,
                    check_sha: None,
                    passed_with: None,
                });
                row.status = RequirementStatus::Passing;
            }
            ledger
        }
        "review" => {
            let findings = ReviewFindings {
                found: true,
                weak_checks: ledger
                    .rows
                    .iter()
                    .map(|row| ReviewWeakCheck {
                        rid: row.rid.as_str().into(),
                        why: "thin".into(),
                    })
                    .collect(),
                ..ReviewFindings::default()
            };
            let gdd = STEPS_GDD.into();
            let options = ApplyOptions {
                gdd_text: Some(&gdd),
                at_ms,
            };
            apply_review_findings(&ledger, &findings, options)
                .unwrap()
                .ledger
        }
        "own" | "own-excluding" => {
            let excluded = if name == "own" {
                Vec::new()
            } else {
                vec!["Ferry: later".into()]
            };
            let assign = AssignOptions {
                excluded,
                final_id: None,
                at_ms,
            };
            ledger.rows = assign_owners(&ledger.rows, &milestones, &assign)
                .unwrap()
                .rows;
            ledger
        }
        "reown" => reown_ledger(&ledger, &milestones, &options).unwrap(),
        "exclude" => {
            options.excluded = vec!["Ferry: later".into()];
            reown_ledger(&ledger, &milestones, &options).unwrap()
        }
        _ => {
            let lantern = "- The lantern must light at night.\n";
            let text = match name {
                "reread" => STEPS_GDD.to_owned(),
                "reworded" => STEPS_GDD.replace("30 seconds", "40 seconds"),
                "cosmetic" => STEPS_GDD.replace("The ferry must dock", "The  Ferry must dock,"),
                "moved" => STEPS_GDD
                    .replace(lantern, "")
                    .replace("## Scores\n", &format!("## Scores\n{lantern}")),
                other => panic!("step {other}"),
            };
            let gdd = GddRef {
                gdd_sha256: "b".repeat(64),
                gdd_revision: 2.0 + n,
            };
            reread_ledger(&ledger, &text.as_str().into(), &gdd, &milestones, &options)
                .unwrap()
                .ledger
        }
    });
}

#[test]
fn a_row_changed_several_times_keeps_the_originals_key_order() {
    replay("ledger-steps.json", |op, campaign| {
        let read = campaign.requirements.clone().unwrap();
        for (n, name) in op.split(' ').enumerate() {
            step(name, campaign, &read, n as f64);
        }
    });
}
