//! The scope words of the manager on ledgers, waivers and replays the original's test file does
//! not make (`fixtures/sb-app/W10-ITG3/scope-held-out.ts`): each step's words and store are
//! the original's.

use sb_acceptance::campaign::scope_types::RequirementRow;
use sb_js::JsString;
use sb_js::json::Value;

use super::super::CampaignCell;
use super::super::tests_camt4::{lossy, run_test};
use super::scope_report::{World, dateless, recorded_cases, string};

fn optional(value: &Value) -> Option<String> {
    value.as_str().map(lossy)
}

/// What was said, against the recorded words.
fn says(w: &World, at: &str, ours: Option<&JsString>, theirs: &Value) {
    let ours = ours.map(|text| dateless(&w.masked(text)));
    let theirs = optional(theirs).map(|text| dateless(&text));
    assert_eq!(ours, theirs, "{at}");
}

/// For each milestone, the rows its checks are written for and the ones that must still pass.
fn judged(w: &World) -> Vec<Value> {
    let ids = |rows: &[RequirementRow]| {
        Value::Array(rows.iter().map(|r| r.rid.as_str().into()).collect())
    };
    let stored = w.stored();
    let milestones: Vec<String> = stored
        .milestones
        .iter()
        .map(|m| m.spec.id.clone())
        .collect();
    let campaign = CampaignCell::new(stored);
    let judged = milestones.iter().map(|id| {
        let own = w.manager.scope_rows_of(&campaign, id).unwrap();
        let own_ids = own.iter().map(|r| r.rid.clone()).collect();
        let regression = w.manager.regression_rows_for(&campaign, &own_ids);
        Value::Array(vec![id.as_str().into(), ids(&own), ids(&regression)])
    });
    judged.collect()
}

async fn step(w: &mut World, at: &str, op: &str, value: &Value) {
    let given = value.as_array().unwrap_or_default();
    match op {
        "saved" => w.fill(value),
        "report" => {
            let text = w.report(w.stored()).await;
            says(w, at, Some(&text), value);
        }
        "rows" => {
            let milestone = given[0].as_str();
            let text = w.manager.describe_rows(Some("chat-1"), milestone).unwrap();
            says(w, at, text.as_ref(), &given[1]);
        }
        "judged" => {
            let ours = Value::Array(judged(w));
            assert_eq!(&ours, value, "{at}");
        }
        "rejudge" => {
            let (chat, id) = (string(&given[0]), optional(&given[1]));
            let text = w
                .manager
                .rejudge_by_command(Some(&chat), id.clone().map(Into::into).as_ref())
                .unwrap();
            says(w, at, text.as_ref(), &given[2]);
            w.is_untouched();
        }
        "waive" => {
            let (before, store) = (w.rig.told.borrow().len(), w.dump());
            let words = given[2..4].iter().map(|v| v.as_str().unwrap().clone());
            let [target, why] = <[JsString; 2]>::try_from(words.collect::<Vec<_>>()).unwrap();
            let answer = w
                .manager
                .waive_by_command(&string(&given[0]), &string(&given[1]), &target, &why)
                .await
                .unwrap();
            let told: Vec<String> = w.rig.told.borrow()[before..]
                .iter()
                .map(|(_, text)| text.clone())
                .collect();
            let theirs: Vec<String> = given[5].as_array().unwrap().iter().map(string).collect();
            assert_eq!(told, theirs, "{at}");
            assert_eq!(Some(answer), given[4].as_bool(), "{at}");
            if !answer {
                assert_eq!(w.dump(), store, "{at}: nothing was written");
            }
        }
        other => panic!("step {other}"),
    }
}

async fn replay(case: sb_replay::Case) {
    let name = case.name.clone();
    let mut w = World::of(case);
    let steps: Vec<Value> = w.steps.by_ref().collect();
    let mut held = Value::Null;
    for (at, recorded) in steps.iter().enumerate() {
        let recorded = recorded.as_array().unwrap();
        let (op, value) = (string(&recorded[0]), &recorded[1]);
        if op == "store" {
            // "same": the step before left the store as it was.
            if value.as_str().is_none() {
                held = value.clone();
            }
            w.holds(&held);
        } else {
            step(&mut w, &format!("{name}, step {at}"), &op, value).await;
        }
    }
}

#[test]
fn the_scope_words_and_stores_are_the_original_s() {
    let cases = recorded_cases("scope-held-out.json");
    assert_eq!(cases.len(), 10);
    run_test(async move {
        for case in cases {
            replay(case).await;
        }
    });
}
