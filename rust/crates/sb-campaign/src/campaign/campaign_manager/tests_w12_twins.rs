//! W12-CAMP1 (F308.1): a damaged ladder holds two milestones with one id and the second is the
//! current one. What the original does then is recorded by `record-twins.ts`.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::rc::Rc;

use sb_acceptance::campaign::model::CampaignState;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::TaskStatus;
use sb_js::json::{self, Value};

use super::tests_camt4::{Rig, milestone, run_test, wait_for};
use super::tests_support::{blank_task, compile, js, sleep};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/twins.json")
}

#[test]
fn the_current_twin_is_the_one_acted_on() {
    for case in sb_replay::load(&fixture()).unwrap() {
        run_test(async move {
            let sb_replay::Outcome::Ok(expected) = &case.expect else {
                panic!("{}", case.name)
            };
            let rig = Rig::new("project");
            let status = case
                .input
                .get("status")
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy();
            let mut campaign = rig.campaign("c1", CampaignState::Executing);
            campaign.milestones = case
                .input
                .get("ladder")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|m| milestone(&json::stringify(m).unwrap()))
                .collect();
            campaign.current_milestone = 1.0;
            rig.save(&campaign);

            let mut task = blank_task("t1", "chat-1", TaskStatus::parse(&status).unwrap());
            task.result = Some(js("the ferry stops at the pier"));
            task.error = case
                .input
                .get("error")
                .and_then(Value::as_str)
                .filter(|e| !e.units().is_empty())
                .cloned();
            task.verification = Some(TaskTestVerdict {
                tests_green: Some(true),
                detail: js("12 passed"),
                unfiltered: Some(true),
                ..TaskTestVerdict::default()
            });
            rig.tasks.give_row(task);

            let mut options = rig.options();
            options.completed_settle_delay_ms = Some(0.0);
            options.retry_adoption_grace_ms = Some(10.0);
            options.max_milestone_attempts = Some(2.0);
            options.verify_compile = Some(Rc::new(|_, _| {
                Box::pin(async {
                    let mut verdict = compile(true, true);
                    verdict.errors = Some(0.0);
                    verdict.detail = Some(js("compiles"));
                    Ok(verdict)
                })
            }));
            let manager = super::CampaignManager::new(options);
            manager.attach_events();
            rig.tasks.emit(
                &format!("task:{status}"),
                "t1",
                "the ferry stops at the pier",
            );
            wait_for("a submit", || rig.tasks.submitted() > 0).await;
            sleep(200.0).await;

            let stored = rig.get("c1");
            let rows: Vec<Value> = stored
                .milestones
                .iter()
                .map(|m| {
                    Value::Array(vec![
                        Value::String(m.spec.title.clone()),
                        m.status.as_str().into(),
                        m.budgets.attempts.into(),
                        m.evidence
                            .task_id
                            .clone()
                            .unwrap_or_default()
                            .as_str()
                            .into(),
                        Value::String(m.evidence.result_excerpt.clone().unwrap_or_default()),
                    ])
                })
                .collect();
            let found = sb_replay::object([
                ("current", stored.current_milestone.into()),
                ("milestones", Value::Array(rows)),
            ]);
            assert_eq!(&found, expected, "{}", case.name);
            manager.dispose().unwrap().await;
        });
    }
}
