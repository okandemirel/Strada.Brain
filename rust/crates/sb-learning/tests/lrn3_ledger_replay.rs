//! Replays what `ledger-record.ts` in `rust/fixtures/sb-learning/W5-LRN3/` recorded from the
//! original.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

#[path = "common/records.rs"]
mod records;

use std::path::Path;

use records::{Shape, boolean, number, string, text};
use sb_js::json::{Object, Value};
use sb_learning::learning::ledger::*;
use sb_learning::learning::storage::learning_storage::{
    CreditSource, ExposureEntry, ExposureJudgement, FeedbackRecord, InstinctCreditRecord, JudgedAs,
    LearningStorage, LearningStorageError, LifecycleEntry,
};
use sb_replay::{Case, Outcome, TempDir};
use sb_sqlite::Db;

const T0: f64 = 1_900_000_000_000.0;

fn must(v: &Value, key: &str) -> String {
    string(v, key).unwrap_or_default()
}

fn num(v: &Value, key: &str) -> f64 {
    number(v, key).unwrap_or_default()
}

fn credit_value(c: &InstinctCreditRecord) -> Value {
    Shape::new()
        .put("instinctId", c.instinct_id.as_str())
        .put("sessionId", c.session_id.as_str())
        .maybe("taskRunId", c.task_run_id.clone())
        .put("success", c.success)
        .put("verdictScore", c.verdict_score)
        .put("source", c.source.as_str())
        .put("confidenceBefore", c.confidence_before)
        .put("confidenceAfter", c.confidence_after)
        .put("statusAt", c.status_at.as_str())
        .put("timestamp", c.timestamp)
        .maybe("exposedAt", c.exposed_at)
        .put("applied", c.applied)
        .done()
}

fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| s.as_str().into()).collect())
}

fn nullable(text: &Option<String>) -> Value {
    text.as_deref().map_or(Value::Null, Into::into)
}

fn entry_value(e: &InstinctLedgerEntry) -> Value {
    let origin = &e.origin;
    let scopes = origin
        .scopes
        .iter()
        .map(|s| {
            Shape::new()
                .put("instinctId", s.instinct_id.as_str())
                .put("projectPath", s.project_path.as_str())
                .put("scopeType", nullable(&s.scope_type))
                .put("userId", nullable(&s.user_id))
                .put("createdAt", s.created_at.clone())
                .done()
        })
        .collect();
    let origin = Shape::new()
        .put("createdAt", origin.created_at.clone())
        .maybe("originSessionId", origin.origin_session_id.clone())
        .put("sourceTrajectoryIds", origin.source_trajectory_ids.clone())
        .maybe("owner", origin.owner.clone())
        .maybe(
            "scopeType",
            origin.scope_type.as_ref().map(|s| s.as_str().to_owned()),
        )
        .put("seeded", origin.seeded)
        .put("scopes", Value::Array(scopes))
        .done();
    let v = &e.evidence;
    let feedback = Shape::new()
        .put("thumbsUp", v.feedback.thumbs_up)
        .put("thumbsDown", v.feedback.thumbs_down)
        .put("teaching", v.feedback.teaching)
        .put("correction", v.feedback.correction)
        .done();
    let evidence = Shape::new()
        .put("for", v.r#for.clone())
        .put("against", v.against)
        .put("shownNotApplied", v.shown_not_applied)
        .put("confidence", v.confidence)
        .put("bayesianAlpha", v.bayesian_alpha)
        .put("bayesianBeta", v.bayesian_beta)
        .put("feedback", feedback)
        .maybe("firstNegativeAt", v.first_negative_at.clone())
        .maybe("lastNegativeAt", v.last_negative_at.clone())
        .put("negativeEvidenceUndated", v.negative_evidence_undated)
        .put("unmeasured", v.unmeasured)
        .done();
    let timeline = e
        .timeline
        .iter()
        .map(|t| {
            Shape::new()
                .put("fromStatus", t.from_status.as_str())
                .put("toStatus", t.to_status.as_str())
                .put("reason", Value::String(t.reason.clone()))
                .put("confidenceAtTransition", t.confidence_at_transition)
                .put("at", t.at.clone())
                .done()
        })
        .collect();
    let f = &e.effect;
    let artifacts = f
        .live_artifacts
        .iter()
        .map(|a| {
            Shape::new()
                .put("id", a.id.as_str())
                .put("name", Value::String(a.name.clone()))
                .put("state", a.state.as_str())
                .done()
        })
        .collect();
    let effect = Shape::new()
        .put("inEffect", f.in_effect)
        .put("why", Value::String(f.why.clone()))
        .maybe("retiredAt", f.retired_at.clone())
        .maybe("retiredReason", f.retired_reason.clone().map(Value::String))
        .put("liveArtifacts", Value::Array(artifacts))
        .maybe(
            "msFromFirstNegativeToRetirement",
            f.ms_from_first_negative_to_retirement,
        )
        .maybe("noEffectAt", f.no_effect_at.clone())
        .maybe(
            "noEffectPendingReason",
            f.no_effect_pending_reason.clone().map(Value::String),
        )
        .maybe(
            "msFromFirstNegativeToNoEffect",
            f.ms_from_first_negative_to_no_effect,
        )
        .maybe("msWrongAndStillInEffect", f.ms_wrong_and_still_in_effect)
        .put("runsAfterRetirement", f.runs_after_retirement)
        .put(
            "runsSettledAfterRetirementExposedBefore",
            f.runs_settled_after_retirement_exposed_before,
        )
        .put(
            "runsAfterRetirementExposureUnknown",
            f.runs_after_retirement_exposure_unknown,
        )
        .done();
    Shape::new()
        .put("id", e.id.as_str())
        .put("name", Value::String(e.name.clone()))
        .put("type", e.r#type.as_str())
        .put("status", e.status.as_str())
        .put("trigger", Value::String(e.trigger.clone()))
        .put("action", Value::String(e.action.clone()))
        .put("origin", origin)
        .put("evidence", evidence)
        .put(
            "runs",
            Value::Array(e.runs.iter().map(|c| credit_value(c)).collect()),
        )
        .put(
            "shownNotApplied",
            Value::Array(
                e.shown_not_applied
                    .iter()
                    .map(|c| credit_value(c))
                    .collect(),
            ),
        )
        .put("timeline", Value::Array(timeline))
        .put("effect", effect)
        .done()
}

fn suspect_value(r: &SuspectGuidance) -> Value {
    Shape::new()
        .put("id", r.id.as_str())
        .put("name", Value::String(r.name.clone()))
        .put("status", r.status.as_str())
        .put("confidence", r.confidence)
        .put("failedRuns", r.failed_runs)
        .put("totalRuns", r.total_runs)
        .put("shownNotApplied", r.shown_not_applied)
        .put("negativeFeedback", r.negative_feedback)
        .maybe("lastFailureAt", r.last_failure_at.clone())
        .maybe("msWrongAndStillInEffect", r.ms_wrong_and_still_in_effect)
        .put("why", r.why.as_str())
        .put("score", r.score.clone())
        .done()
}

fn coverage_value(c: &ExposureCoverage) -> Value {
    let rows = c
        .per_instinct
        .iter()
        .map(|r| {
            Shape::new()
                .put("instinctId", r.instinct_id.as_str())
                .put("shown", r.shown)
                .put("judged", r.judged)
                .put("unjudged", r.unjudged)
                .put("firstShownAt", r.first_shown_at)
                .put("lastShownAt", r.last_shown_at)
                .done()
        })
        .collect();
    Shape::new()
        .put("measured", c.measured)
        .put("shown", c.shown)
        .put("judged", c.judged)
        .put("unjudged", c.unjudged)
        .maybe("since", c.since)
        .put("until", c.until)
        .maybe("retentionDays", c.retention_days)
        .put("windowExceedsRetention", c.window_exceeds_retention)
        .put("perInstinct", Value::Array(rows))
        .done()
}

type Thrown = (String, String);

fn storage_error(e: LearningStorageError) -> Thrown {
    (e.name().to_owned(), e.to_string())
}

fn ledger_error(e: LedgerError) -> Thrown {
    (e.name().to_owned(), e.to_string())
}

fn step(storage: &LearningStorage, s: &[Value]) -> Result<Value, Thrown> {
    let null = Value::Null;
    let a = s.get(1).unwrap_or(&null);
    let b = s.get(2).unwrap_or(&null);
    let pair = |first: Value, second: Value| Value::Array(vec![first, second]);
    Ok(match s[0].as_str().unwrap().to_string_lossy().as_str() {
        "instinct" => {
            storage
                .create_instinct(&records::instinct(a), None)
                .map_err(storage_error)?;
            Value::Null
        }
        "credit" => {
            storage
                .record_instinct_credit(&InstinctCreditRecord {
                    instinct_id: must(a, "instinctId"),
                    session_id: must(a, "sessionId"),
                    task_run_id: string(a, "taskRunId"),
                    success: boolean(a, "success").unwrap(),
                    verdict_score: num(a, "verdictScore"),
                    source: if must(a, "source") == "terminal" {
                        CreditSource::Terminal
                    } else {
                        CreditSource::Observed
                    },
                    confidence_before: num(a, "confidenceBefore"),
                    confidence_after: num(a, "confidenceAfter"),
                    status_at: must(a, "statusAt"),
                    timestamp: num(a, "timestamp"),
                    exposed_at: number(a, "exposedAt"),
                    applied: boolean(a, "applied").unwrap_or(true),
                })
                .map_err(storage_error)?;
            Value::Null
        }
        "feedback" => {
            storage
                .store_feedback(&FeedbackRecord {
                    id: must(a, "id"),
                    r#type: must(a, "type"),
                    user_id: None,
                    instinct_ids: text(a, "instinctIds"),
                    content: None,
                    scope_type: None,
                    source: None,
                    created_at: num(a, "createdAt"),
                })
                .map_err(storage_error)?;
            Value::Null
        }
        "lifecycle" => {
            storage
                .write_lifecycle_log(&LifecycleEntry {
                    instinct_id: must(a, "instinctId"),
                    from_status: must(a, "fromStatus").as_str().into(),
                    to_status: must(a, "toStatus").as_str().into(),
                    reason: text(a, "reason").unwrap_or_default(),
                    confidence_at_transition: num(a, "confidenceAtTransition"),
                    bayesian_alpha: num(a, "bayesianAlpha"),
                    bayesian_beta: num(a, "bayesianBeta"),
                    observation_count: num(a, "observationCount"),
                    timestamp: num(a, "timestamp"),
                })
                .map_err(storage_error)?;
            Value::Null
        }
        "artifact" => {
            storage
                .upsert_runtime_artifact(&records::artifact(a))
                .map_err(storage_error)?;
            Value::Null
        }
        "scope" => {
            storage
                .add_instinct_scope_v2(
                    &a.as_str().unwrap().to_string_lossy(),
                    &must(b, "path"),
                    string(b, "type").as_deref(),
                    string(b, "user").as_deref(),
                )
                .map_err(storage_error)?;
            Value::Null
        }
        "exposure" => {
            storage
                .record_instinct_exposure(&ExposureEntry {
                    instinct_id: must(a, "instinctId"),
                    session_id: must(a, "sessionId"),
                    task_run_id: None,
                    shown_at: num(a, "shownAt"),
                })
                .map_err(storage_error)?;
            Value::Null
        }
        "judge" => Value::Bool(
            storage
                .mark_instinct_exposure_judged(&ExposureJudgement {
                    instinct_id: must(a, "instinctId"),
                    session_id: must(a, "sessionId"),
                    task_run_id: None,
                    judged_as: JudgedAs::Credited,
                    judged_at: None,
                })
                .map_err(storage_error)?,
        ),
        "ledger" => {
            let options = LedgerOptions {
                run_limit: number(b, "runLimit"),
                now: number(b, "now"),
            };
            let id = a.as_str().unwrap().to_string_lossy();
            match build_instinct_ledger(storage, &id, options).map_err(ledger_error)? {
                None => Value::Null,
                Some(entry) => pair(
                    entry_value(&entry),
                    Value::String(render_ledger_entry(&entry).map_err(ledger_error)?),
                ),
            }
        }
        "suspects" => {
            let options = SuspectOptions {
                limit: number(a, "limit"),
                now: number(a, "now"),
                include_retired: boolean(a, "includeRetired"),
            };
            let rows = find_suspect_guidance(storage, options).map_err(ledger_error)?;
            pair(
                Value::Array(rows.iter().map(suspect_value).collect()),
                Value::String(render_suspects(&rows).map_err(ledger_error)?),
            )
        }
        "search" => {
            let query = a.as_str().unwrap();
            let found =
                search_guidance(storage, query, number(b, "limit")).map_err(ledger_error)?;
            Value::Array(
                found
                    .into_iter()
                    .map(|m| {
                        Shape::new()
                            .put("id", m.id.as_str())
                            .put("name", Value::String(m.name))
                            .put("status", m.status.as_str())
                            .put("confidence", m.confidence)
                            .put("trigger", Value::String(m.trigger))
                            .put("action", Value::String(m.action))
                            .done()
                    })
                    .collect(),
            )
        }
        "coverage" => {
            let options = CoverageOptions {
                since_ms: number(a, "sinceMs"),
                now: number(a, "now"),
                retention_days: number(a, "retentionDays"),
            };
            let coverage = exposure_coverage(storage, options).map_err(ledger_error)?;
            pair(
                coverage_value(&coverage),
                Value::String(
                    render_exposure_coverage(&coverage)
                        .map_err(ledger_error)?
                        .as_str()
                        .into(),
                ),
            )
        }
        "retire" => {
            let id = a.as_str().unwrap().to_string_lossy();
            let result = retire_guidance(
                storage,
                &id,
                text(b, "reason").unwrap_or_default(),
                text(b, "actor").unwrap_or_default(),
                boolean(b, "quarantine"),
                number(b, "now"),
            )
            .map_err(ledger_error)?;
            let rendered = match &result.entry {
                Some(entry) => Value::String(render_ledger_entry(entry).map_err(ledger_error)?),
                None => Value::Null,
            };
            let value = Shape::new()
                .put("ok", result.ok)
                .put("detail", result.detail.as_str())
                .maybe("entry", result.entry.as_ref().map(entry_value))
                .done();
            pair(value, rendered)
        }
        "duration" => Value::String(
            format_duration_ms(a.as_number().unwrap())
                .unwrap()
                .as_str()
                .into(),
        ),
        "retrievable" => Value::Bool(is_retrievable_status(
            &a.as_str().unwrap().to_string_lossy(),
        )),
        other => panic!("unknown step {other}"),
    })
}

/// Members sorted, `undefined` ones left out.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut members: Vec<_> = object
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Undefined))
                .map(|(k, v)| (k.clone(), sorted(v)))
                .collect();
            members.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(members.into_iter().collect::<Object>())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

fn run_case(case: &Case) -> Outcome {
    let input = case.input.clone();
    let done = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = done.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        while sb_rt::date_now() < T0 {
            sb_rt::sleep((T0 - sb_rt::date_now()).min(1e9)).await;
        }
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage =
            LearningStorage::with_strada_home(db, dir.join("ledger.db"), dir.join("home"));
        storage.initialize().unwrap();
        let steps = input.as_array().unwrap();
        let results: Result<Vec<Value>, Thrown> = steps
            .iter()
            .map(|s| step(&storage, s.as_array().unwrap()))
            .collect();
        storage.close().unwrap();
        *out.borrow_mut() = Some(match results {
            Ok(values) => Outcome::Ok(sorted(&Value::Array(values))),
            Err((name, message)) => Outcome::error(name, message),
        });
    })
    .unwrap();
    done.borrow_mut().take().unwrap()
}

fn check(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-learning/W5-LRN3")
        .join(name);
    let cases: Vec<Case> = sb_replay::load(&path)
        .unwrap()
        .into_iter()
        .map(|mut case| {
            if let Outcome::Ok(value) = &case.expect {
                case.expect = Outcome::Ok(sorted(value));
            }
            case
        })
        .collect();
    let report = sb_replay::replay(&cases, run_case);
    assert!(report.failed == 0, "{name}: {report}");
}

#[test]
fn recorded_ledger_cases_replay_equal() {
    check("ledger.json");
}

#[test]
fn held_out_ledger_cases_replay_equal() {
    check("ledger-heldout.json");
}
