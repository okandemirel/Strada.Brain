//! Greens whose proof is absent or refused, read from records only.

use sb_js::JsString;

use super::model::DeliveryPackageFacts;
use crate::campaign::model::{CampaignState, MilestoneStatus, VisualEvidence};
use crate::campaign::scope::{cat, join};

#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryFalseGreen {
    /// The claim as the system made it.
    pub claim: JsString,
    /// Why that claim is not the measurement it looks like.
    pub root_cause: JsString,
    /// The record this was read from.
    pub source: JsString,
}

pub fn collect_false_greens(facts: &DeliveryPackageFacts) -> Vec<DeliveryFalseGreen> {
    let mut out = Vec::new();
    let mut push = |claim: &JsString, root_cause: JsString, source: JsString| {
        out.push(DeliveryFalseGreen {
            claim: claim.clone(),
            root_cause,
            source,
        });
    };
    for m in &facts.campaign.milestones {
        if m.status != MilestoneStatus::Green {
            continue;
        }
        let e = &m.evidence;
        let id = &m.spec.id;
        let claim = cat!(m.spec.title, " landed green");
        let at = |field: &str| JsString::from(format!("sprint {id}: {field}"));
        match &e.compile_verdict {
            None => push(
                &claim,
                "the tree was never compiled for this sprint".into(),
                at("no compileVerdict"),
            ),
            Some(c) if !c.ran => {
                let why = c.detail.clone().unwrap_or_else(|| "no verifier".into());
                push(
                    &claim,
                    cat!("compile NOT measured — ", why),
                    at("compileVerdict.ran = false"),
                );
            }
            Some(c) => {
                if let Some(refused) = &c.refused {
                    push(
                        &claim,
                        cat!("the compile proof was REFUSED — ", refused),
                        at("compileVerdict.refused"),
                    );
                }
            }
        }
        if e.test_verdict.is_none() {
            push(
                &claim,
                "no test run was ever observed for this sprint".into(),
                at("no testVerdict"),
            );
        } else if e.test_verdict_unfiltered != Some(true) {
            push(
                &claim,
                "its green test run was FILTERED — what the rest of the suite does was never observed"
                    .into(),
                at("testVerdictUnfiltered is not true"),
            );
        }
        if let Some(failures) = e.test_failures.as_ref().filter(|f| !f.is_empty()) {
            push(
                &claim,
                cat!(
                    "the suite reported these tests FAILING — ",
                    join(&failures[..failures.len().min(5)], ", ")
                ),
                at("testFailures"),
            );
        }
        if let Some(
            evidence @ (VisualEvidence::NoneGateNotDemanded | VisualEvidence::NoneGateSpent),
        ) = e.visual_evidence
        {
            let why = if evidence == VisualEvidence::NoneGateSpent {
                "no fresh captured frame even after the visual bounce"
            } else {
                "no fresh captured frame, and the visual gate never ran — the sprint prompt never demanded a capture"
            };
            push(
                &claim,
                why.into(),
                at(&format!("visualEvidence = {}", evidence.as_str())),
            );
        }
    }
    // A dispatch that came back refused, or never came back.
    for row in facts.receipts.iter().flatten() {
        let claim = cat!(
            row.kind,
            " receipt for run ",
            JsString::from(row.run_id.as_str()).slice(0, Some(8))
        );
        if row.state == "refused" {
            let why = format!(
                "REFUSED ({}): {}",
                row.refusal.as_deref().unwrap_or("unknown"),
                row.detail.as_deref().unwrap_or("no detail recorded")
            );
            push(&claim, why.into(), "the evidence ledger".into());
        } else if row.state == "pending" {
            push(
                &claim,
                "the run was dispatched and no receipt came back — its provenance is unverified"
                    .into(),
                "the evidence ledger".into(),
            );
        }
    }
    let never_green = facts
        .campaign
        .milestones
        .iter()
        .filter(|m| m.status != MilestoneStatus::Green)
        .count();
    if facts.campaign.state == CampaignState::Done && never_green > 0 {
        push(
            &"the campaign is done".into(),
            format!("{never_green} sprint(s) never landed green").into(),
            "the campaign record".into(),
        );
    }
    out
}
