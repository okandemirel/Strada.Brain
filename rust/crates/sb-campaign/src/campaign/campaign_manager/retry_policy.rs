//! The repair budget of a requirement.

use sb_acceptance::campaign::model::CampaignMilestone;
use sb_acceptance::campaign::requirement_identity::decode_requirement;
use sb_js::{JsError, JsString};

use super::coverage::coverage_gap_of;
use super::ledger_sync::gap_key;

/// The requirement text a capability gap is scheduled as.
pub fn capability_gap_work(gap: &JsString) -> JsString {
    let mut out = JsString::from("work no tool was available for: ");
    out.push(gap);
    out
}

/// How many repair sprints one requirement may have before the campaign reports it instead.
pub const MAX_REPAIRS_PER_REQUIREMENT: usize = 2;

/// The requirements of these candidates that still have a repair left, and the spent ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepairBudget {
    pub schedulable: Vec<JsString>,
    pub spent: Vec<JsString>,
}

pub fn with_repair_budget(
    candidates: &[JsString],
    milestones: &[CampaignMilestone],
) -> Result<RepairBudget, JsError> {
    let mut budget = RepairBudget::default();
    for item in candidates {
        if repairs_for_requirement(milestones, item)? >= MAX_REPAIRS_PER_REQUIREMENT {
            budget.spent.push(item.clone());
        } else {
            budget.schedulable.push(item.clone());
        }
    }
    Ok(budget)
}

pub fn repairs_for_requirement(
    milestones: &[CampaignMilestone],
    requirement: &JsString,
) -> Result<usize, JsError> {
    let key = gap_key(requirement)?;
    // A LEDGER ROW IS REPAIRED BY EVERY SPRINT THAT CARRIES IT, not only by the one named
    // after it.
    let rid = decode_requirement(requirement)?.identity.map(|i| i.id);
    let mut count = 0;
    for m in milestones {
        if !m.spec.id.starts_with("mcov") {
            continue;
        }
        if gap_key(&coverage_gap_of(m)?)? == key
            || rid.as_ref().is_some_and(|rid| {
                !rid.is_empty()
                    && m.spec
                        .requirement_ids
                        .as_ref()
                        .is_some_and(|ids| ids.contains(rid))
            })
        {
            count += 1;
        }
    }
    Ok(count)
}
