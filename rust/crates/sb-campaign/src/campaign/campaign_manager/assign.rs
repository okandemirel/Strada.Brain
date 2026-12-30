//! Assigning milestone keys the stored ladder may not hold yet, in the original's order.

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::CampaignMilestone;

/// Change every milestone; keys they gain are stored in the order of `keys`.
pub(crate) fn assign_ladder<T>(
    campaign: &mut StoredCampaign,
    keys: &[&str],
    work: impl FnOnce(&mut StoredCampaign) -> T,
) -> T {
    campaign.freeze_milestone_order();
    let out = work(campaign);
    campaign.order_ladder_keys(keys);
    out
}

/// Change the milestone at `at`, or put one there; the others gain no key.
pub(crate) fn assign_at<T>(
    campaign: &mut StoredCampaign,
    at: usize,
    keys: &[&str],
    work: impl FnOnce(&mut StoredCampaign) -> T,
) -> T {
    campaign.freeze_milestone_order();
    let out = work(campaign);
    campaign.order_milestone_keys(at, keys);
    out
}

/// The same for one milestone, named by id; `None` when the ladder no longer holds it.
pub(crate) fn assign_milestone<T>(
    campaign: &mut StoredCampaign,
    milestone_id: &str,
    keys: &[&str],
    work: impl FnOnce(&mut CampaignMilestone) -> T,
) -> Option<T> {
    let mut all = campaign.milestones.iter();
    let at = all.position(|m| m.spec.id == milestone_id)?;
    assign_at(campaign, at, keys, |c| c.milestones.get_mut(at).map(work))
}
