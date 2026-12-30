//! The recorded helpers of `campaign-manager.ts` (`fixtures/sb-campaign/W9-CAM2/record-modules.ts`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_acceptance::campaign::model::{CampaignMilestone, MilestoneSpec, MilestoneStatus};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, object};

use super::commands::{AMEND_GDD_RE, APPROVE_RE, CANCEL_RE, REVISE_RE, REVIVE_RE};
use super::coverage::{
    coverage_gap_items, coverage_gap_of, coverage_requirement_of, is_art_gap, unscheduled_gaps,
};
use super::gdd_repository::{gdd_name_distance, held_document_name, is_gdd_name, drafted_gdd_paths};
use super::ledger_sync::{
    closure_holds, gap_key, reconcile_capability_gaps, requirement_key, restore_legacy_wordings,
};
use super::player_verification::{not_a_player_here, unmeasurable_proof, unrunnable_here};
use super::project_repo::{attempt_run_id, normalize_rel};
use super::prompts::gdd_draft_prompt;
use super::report::capitalised;
use super::retry_policy::{capability_gap_work, repairs_for_requirement, with_repair_budget};
use super::revive_scheduler::is_outage_caused_settle;
use super::settle::classify::{
    capability_gap_in, has_unmeasurable_proof, playthrough_failure_tag, proof_signature,
    proofs_span_two_revisions,
};
use super::settle::time_box::strip_time_box_directives;
use crate::re::Rx;

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null))
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).and_then(Value::as_str).cloned()
}

fn must(value: &Value, key: &str) -> JsString {
    text(value, key).unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    get(value, key).and_then(Value::as_bool).unwrap_or(false)
}

fn num(value: &Value, key: &str) -> Option<f64> {
    get(value, key).and_then(Value::as_number)
}

fn list(value: &Value, key: &str) -> Vec<JsString> {
    get(value, key)
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

fn strings(all: Vec<JsString>) -> Value {
    Value::Array(all.into_iter().map(Value::String).collect())
}

fn or_null(value: Option<JsString>) -> Value {
    value.map_or(Value::Null, Value::String)
}

fn milestone(v: &Value) -> CampaignMilestone {
    let mut m = CampaignMilestone {
        spec: MilestoneSpec {
            id: must(v, "id").to_string_lossy(),
            title: must(v, "title"),
            prompt: must(v, "prompt"),
            coverage_gap: text(v, "coverageGap"),
            from_audit: get(v, "fromAudit").and_then(Value::as_bool),
            ..MilestoneSpec::default()
        },
        status: match must(v, "status").to_string_lossy().as_str() {
            "running" => MilestoneStatus::Running,
            "green" => MilestoneStatus::Green,
            "failed" => MilestoneStatus::Failed,
            _ => MilestoneStatus::Pending,
        },
        evidence: Default::default(),
        budgets: Default::default(),
    };
    m.budgets.attempts = num(v, "attempts").unwrap_or(0.0);
    m.evidence.attempt_started_at_ms = num(v, "attemptStartedAtMs");
    m.evidence.started_at_ms = num(v, "startedAtMs");
    m
}

fn text_case(t: &JsString) -> Value {
    let units = t.units();
    let trimmed = sb_js::trim_units(units);
    let lossy = t.to_string_lossy();
    object([
        ("capabilityGapIn", or_null(capability_gap_in(t).unwrap())),
        ("stripTimeBox", strip_time_box_directives(t).unwrap().into()),
        (
            "unmeasurable",
            has_unmeasurable_proof(std::slice::from_ref(t)).unwrap().into(),
        ),
        ("playthroughTag", playthrough_failure_tag(units).into()),
        ("capabilityWork", capability_gap_work(t).into()),
        ("artGap", is_art_gap(t).unwrap().into()),
        ("requirementKey", requirement_key(t).unwrap().into()),
        ("gapKey", gap_key(t).unwrap().into()),
        ("normalizeRel", normalize_rel(&lossy).unwrap().into()),
        ("capitalised", capitalised(t).into()),
        ("nameDistance", gdd_name_distance(&lossy).unwrap().into()),
        ("gddName", is_gdd_name(&lossy).unwrap().into()),
        ("drafted", strings(drafted_gdd_paths(t).unwrap())),
        ("held", held_document_name(Some(&lossy)).into()),
        ("approve", APPROVE_RE.test(trimmed).unwrap().into()),
        (
            "revise",
            REVISE_RE
                .exec(trimmed)
                .unwrap()
                .and_then(|m| {
                    m.group(trimmed, 1)
                        .map(|g| JsString::from_units(sb_js::trim_units(g).to_vec()))
                })
                .map_or(Value::Null, Value::String),
        ),
        ("amend", AMEND_GDD_RE.test(trimmed).unwrap().into()),
        ("revive", REVIVE_RE.test(trimmed).unwrap().into()),
        ("cancel", CANCEL_RE.test(trimmed).unwrap().into()),
        ("notPlayer", not_a_player_here(units).unwrap().into()),
        ("unrunnable", unrunnable_here(units).unwrap().into()),
        ("unmeasurableProof", unmeasurable_proof(units).unwrap().into()),
    ])
}

fn ladder_case(input: &Value) -> Value {
    let milestones: Vec<CampaignMilestone> = get(input, "milestones")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(milestone)
        .collect();
    let candidates = list(input, "candidates");
    let pending = get(input, "pending").map(|_| list(input, "pending"));
    let budget = with_repair_budget(&candidates, &milestones).unwrap();
    let requirements = milestones
        .iter()
        .map(|m| {
            let r = coverage_requirement_of(m).unwrap();
            object([("text", r.text.into()), ("identified", r.identified.into())])
        })
        .collect();
    let gaps = milestones
        .iter()
        .map(|m| coverage_gap_of(m).unwrap())
        .collect();
    let items = milestones
        .iter()
        .map(|m| strings(coverage_gap_items(m)))
        .collect();
    let run_ids = milestones
        .iter()
        .map(|m| attempt_run_id(m).into())
        .collect();
    let unscheduled = unscheduled_gaps(&candidates, &milestones, flag(input, "reopen")).unwrap();
    let repairs = repairs_for_requirement(&milestones, &must(input, "requirement")).unwrap();
    let restored =
        restore_legacy_wordings(&milestones, pending.as_deref(), &list(input, "named")).unwrap();
    let mut reconciled = milestones;
    let changed = reconcile_capability_gaps(&mut reconciled).unwrap();
    let after = reconciled
        .iter()
        .map(|m| {
            Value::Array(vec![
                m.status.as_str().into(),
                or_null(m.spec.coverage_gap.clone()),
            ])
        })
        .collect();
    object([
        ("unscheduled", strings(unscheduled)),
        (
            "budget",
            object([
                ("schedulable", strings(budget.schedulable)),
                ("spent", strings(budget.spent)),
            ]),
        ),
        ("repairs", (repairs as f64).into()),
        ("requirements", Value::Array(requirements)),
        ("gaps", strings(gaps)),
        ("items", Value::Array(items)),
        ("runIds", Value::Array(run_ids)),
        ("restored", strings(restored)),
        (
            "reconciled",
            object([
                ("changed", strings(changed)),
                ("milestones", Value::Array(after)),
            ]),
        ),
    ])
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    Outcome::Ok(match case.op.as_str() {
        "text" => text_case(&must(input, "text")),
        "outage" => is_outage_caused_settle(
            &must(input, "text"),
            num(input, "cooling").unwrap_or(0.0),
            num(input, "since").unwrap_or(f64::INFINITY),
            num(input, "during").unwrap_or(0.0),
        )
        .unwrap()
        .into(),
        "draft-prompt" => gdd_draft_prompt(
            &must(input, "idea"),
            text(input, "note").as_ref(),
            text(input, "path").map(|p| p.to_string_lossy()).as_deref(),
        )
        .into(),
        "proofs" => object([
            (
                "span",
                proofs_span_two_revisions(
                    &must(input, "before").to_string_lossy(),
                    &must(input, "after").to_string_lossy(),
                )
                .into(),
            ),
            (
                "signature",
                proof_signature(
                    &list(input, "missing"),
                    flag(input, "structure"),
                    flag(input, "compile"),
                )
                .unwrap()
                .into(),
            ),
        ]),
        "ladder" => ladder_case(input),
        "closure" => closure_holds(
            get(input, "closed").and_then(Value::as_bool),
            text(input, "at").map(|t| t.to_string_lossy()).as_deref(),
            &must(input, "now").to_string_lossy(),
        )
        .into(),
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn the_helpers_answer_as_the_original() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM2/modules.json");
    assert_replay(&path, run);
}
