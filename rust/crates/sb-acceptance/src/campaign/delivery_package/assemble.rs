//! The package from facts somebody else measured: no filesystem, no git, no clock beyond `now`.

use sb_js::JsString;
use sb_js::json::Value;

use super::model::{
    DeliveryError, DeliveryPackage, DeliveryPackageFacts, DeliveryPieceState,
    MAX_DELIVERY_RECEIPTS, MAX_FALSE_GREENS,
};
use super::pieces::{
    artifact_piece, cap, checklist_piece, cost_piece, count, diff_piece, gaps_piece, object,
    playthrough_piece, run_command_piece,
};
use super::verdicts::{DeliveryFalseGreen, collect_false_greens};
use crate::campaign::evidence_ledger::describe_ledger_row;

fn false_green(fg: &DeliveryFalseGreen) -> Value {
    Value::Object(object(vec![
        ("claim", fg.claim.clone().into()),
        ("rootCause", fg.root_cause.clone().into()),
        ("source", fg.source.clone().into()),
    ]))
}

pub fn assemble_delivery_package(
    facts: &DeliveryPackageFacts,
) -> Result<DeliveryPackage, DeliveryError> {
    let now = facts.now.unwrap_or_else(sb_rt::date_now);
    let pieces = [
        diff_piece(facts),
        artifact_piece(facts)?,
        run_command_piece(facts),
        playthrough_piece(facts),
        checklist_piece(facts)?,
        gaps_piece(facts)?,
        cost_piece(facts)?,
    ];
    let greens = collect_false_greens(facts);
    let (false_greens, greens_omitted) = cap(&greens, MAX_FALSE_GREENS);
    let rows = facts.receipts.as_deref().unwrap_or_default();
    let lines: Vec<JsString> = rows.iter().map(describe_ledger_row).collect();
    let (kept, omitted) = cap(&lines, MAX_DELIVERY_RECEIPTS);
    let mut receipts: Vec<Value> = kept.iter().cloned().map(Value::String).collect();
    if omitted > 0 {
        receipts.push(
            format!("+{omitted} earlier dispatch(es) in this sprint")
                .as_str()
                .into(),
        );
    }
    let m = facts.campaign.final_milestone();
    let of = |state| count(pieces.iter().filter(|p| p.state == state).count());
    let completeness = object(vec![
        ("of", count(pieces.len())),
        ("present", of(DeliveryPieceState::Present)),
        ("failed", of(DeliveryPieceState::Failed)),
        ("missing", of(DeliveryPieceState::Missing)),
        ("notMeasured", of(DeliveryPieceState::NotMeasured)),
    ]);
    // `...(m?.taskId ? { taskId: m.taskId } : {})`: an empty id is left out.
    let id = |id: Option<&str>| {
        id.filter(|id| !id.is_empty())
            .map_or(Value::Undefined, Value::from)
    };
    let task_id = id(m.and_then(|m| m.evidence.task_id.as_deref()));
    let milestone_id = id(m.map(|m| m.spec.id.as_str()));
    let title = m.map_or_else(
        || JsString::from(format!("Campaign {}", facts.campaign.id)),
        |m| m.spec.title.clone(),
    );
    let receipts_note = if receipts.is_empty() {
        facts
            .receipts_note
            .clone()
            .unwrap_or_else(|| {
                "No producer dispatch was recorded for this sprint — nothing binds these proofs to the invocations that made them."
                    .into()
            })
            .into()
    } else {
        Value::Undefined
    };
    let document = object(vec![
        ("schemaVersion", Value::Number(1.0)),
        ("campaignId", facts.campaign.id.as_str().into()),
        ("taskId", task_id),
        ("milestoneId", milestone_id),
        ("title", title.into()),
        ("projectRoot", facts.campaign.project_root.as_str().into()),
        ("campaignState", facts.campaign.state.as_str().into()),
        ("assembledAt", Value::Number(now)),
        (
            "pieces",
            Value::Array(
                pieces
                    .into_iter()
                    .map(|p| Value::Object(p.document))
                    .collect(),
            ),
        ),
        (
            "falseGreens",
            Value::Array(false_greens.iter().map(false_green).collect()),
        ),
        (
            "falseGreensOmitted",
            if greens_omitted > 0 {
                count(greens_omitted)
            } else {
                Value::Undefined
            },
        ),
        ("receipts", Value::Array(receipts)),
        ("receiptsNote", receipts_note),
        ("completeness", Value::Object(completeness)),
    ]);
    Ok(DeliveryPackage::from_document(document))
}
