//! The calls only the checks' cases (`check-record.ts`) make.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::learning::types::TrustLevel;
use sb_js::json::{self, Value};
use sb_js::{JsString, Regex};
use sb_learning::learning::ledger::{
    CoverageOptions, LedgerOptions, SuspectOptions, build_instinct_ledger, exposure_coverage,
    find_suspect_guidance, render_exposure_coverage, render_ledger_entry, render_suspects,
};
use sb_learning::learning::pipeline::learning_pipeline::{TrustSignalParams, WarningVerdict};
use sb_rt::learning::run_provenance::{RunProvenance, with_run_provenance};
use sb_rt::start;

use super::inputs::{flag, must};
use super::world::{Answer, World, failed, outcome};
use crate::records::string;

fn level(level: Option<TrustLevel>) -> Answer {
    Ok(level.map_or(Value::Null, |l| l.as_str().into()))
}

impl World {
    pub(super) async fn extra(&self, op: &str, a: &Value, b: &Value) -> Answer {
        let word = || {
            a.as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        let storage = self.storage();
        match op {
            "signal" => level(
                self.pipeline()
                    .record_human_trust_signal(&TrustSignalParams {
                        instinct_id: must(a, "instinctId"),
                        user_id: string(a, "userId"),
                        requester_user_id: string(a, "requesterUserId"),
                        run_id: string(a, "runId"),
                        approval: must(a, "signal") == "approval",
                    }),
            ),
            "warned" => level(self.pipeline().record_warning_verdict(&WarningVerdict {
                instinct_id: must(a, "instinctId"),
                tool_name: must(a, "toolName"),
                user_id: string(a, "userId"),
                requester_user_id: string(a, "requesterUserId"),
                run_id: string(a, "runId"),
                accepted: flag(a, "accepted"),
            })),
            "scope" => storage
                .add_instinct_scope_v2(
                    &word(),
                    &must(b, "path"),
                    string(b, "type").as_deref(),
                    string(b, "user").as_deref(),
                )
                .map(|_| Value::Null)
                .map_err(failed),
            "as" => {
                let run = RunProvenance {
                    run_id: string(a, "runId"),
                    campaign_id: string(a, "campaignId"),
                    unattended: None,
                };
                let call = self.call(b.clone());
                let task =
                    with_run_provenance(Some(run), || start(async move { Rc::new(call.await) }));
                (*task.await).clone()
            }
            "many" => {
                let step = json::stringify(b).unwrap();
                for i in 0..a.as_number().unwrap() as usize {
                    let step = json::parse(&step.replace("%i", &i.to_string())).unwrap();
                    self.call(step).await?;
                }
                Ok(Value::Null)
            }
            "together" => {
                let ended = Rc::new(RefCell::new(Vec::new()));
                let tasks: Vec<_> = a
                    .as_array()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .map(|(i, step)| {
                        let (call, ended) = (self.call(step.clone()), ended.clone());
                        start(async move {
                            let answer = Value::Object(outcome(call.await));
                            ended
                                .borrow_mut()
                                .push(Value::Array(vec![(i as f64).into(), answer]));
                        })
                    })
                    .collect();
                for task in tasks {
                    task.await;
                }
                Ok(Value::Array(ended.take()))
            }
            "ticks" => {
                for _ in 0..a.as_number().unwrap() as usize {
                    sb_rt::yield_now().await;
                }
                Ok(Value::Null)
            }
            "ledger" => {
                let entry = build_instinct_ledger(&storage, &word(), LedgerOptions::default())
                    .map_err(failed)?;
                entry.map_or(Ok(Value::Null), |e| {
                    render_ledger_entry(&e).map(Value::String).map_err(failed)
                })
            }
            "suspects" => {
                let options = SuspectOptions {
                    include_retired: a.as_bool(),
                    ..Default::default()
                };
                let rows = find_suspect_guidance(&storage, options).map_err(failed)?;
                render_suspects(&rows).map(Value::String).map_err(failed)
            }
            "coverage" => {
                let options = CoverageOptions {
                    retention_days: Some(90.0),
                    ..Default::default()
                };
                let coverage = exposure_coverage(&storage, options).map_err(failed)?;
                let text = render_exposure_coverage(&coverage).map_err(failed)?;
                // Equal rows come in the order of their drawn ids: the lines are compared as a set.
                let mut drawn = Regex::new("instinct_[0-9a-f-]+", "g").unwrap();
                let text = drawn.replace_with(&text, |_| "drawn".to_owned()).unwrap();
                let mut lines: Vec<&str> = text.split('\n').collect();
                lines.sort_unstable();
                Ok(Value::Array(lines.into_iter().map(Value::from).collect()))
            }
            other => panic!("unknown op {other}"),
        }
    }
}
