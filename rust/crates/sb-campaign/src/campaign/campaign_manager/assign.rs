//! Assigning milestone keys the stored ladder may not hold yet, in the original's order.

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::CampaignMilestone;

/// Change the ladder; keys a milestone gains are stored in the order of `keys`.
pub(crate) fn assign_ladder<T>(
    campaign: &mut StoredCampaign,
    keys: &[&str],
    work: impl FnOnce(&mut StoredCampaign) -> T,
) -> T {
    campaign.freeze_milestone_order();
    let out = work(campaign);
    for at in 0..campaign.milestones.len() {
        campaign.order_milestone_keys(at, keys);
    }
    out
}

/// The same for one milestone, named by id; `None` when the ladder no longer holds it.
pub(crate) fn assign_milestone<T>(
    campaign: &mut StoredCampaign,
    milestone_id: &str,
    keys: &[&str],
    work: impl FnOnce(&mut CampaignMilestone) -> T,
) -> Option<T> {
    assign_ladder(campaign, keys, |campaign| {
        campaign
            .milestones
            .iter_mut()
            .find(|m| m.spec.id == milestone_id)
            .map(work)
    })
}
