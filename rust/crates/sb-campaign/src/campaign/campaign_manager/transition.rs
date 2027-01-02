//! Task ownership, carried-out stops and the one synchronous save.

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::{Campaign, CampaignMilestone, CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_ledger::sync_requirement_ids;
use sb_acceptance::campaign::scope_report::carry_waivers;
use sb_js::JsString;
use sb_rt::date_now;

use super::manager::{info, warn};
use super::{CampaignCell, CampaignManager};
use crate::Error;

/// How many lineage roots one milestone's ownership ledger keeps.
pub const OWNERSHIP_LEDGER_LIMIT: usize = 500;

/// Record a task this milestone owns, newest last.
pub fn remember_owned_task(milestone: &mut CampaignMilestone, task_id: &str) {
    let mut owned = milestone.evidence.task_ids.take().unwrap_or_default();
    if owned.iter().any(|id| id == task_id) {
        milestone.evidence.task_ids = Some(owned);
        return;
    }
    owned.push(task_id.to_owned());
    // Bounded at BOTH ends: the earliest entries are the abandoned roots the executor can
    // still resurrect.
    if owned.len() > OWNERSHIP_LEDGER_LIMIT {
        warn(
            "Campaign ownership ledger is full — the oldest lineages can no longer be retired",
            [
                ("milestone", milestone.spec.id.as_str().into()),
                ("owned", (owned.len() as f64).into()),
            ],
        );
        let half = OWNERSHIP_LEDGER_LIMIT / 2;
        let newest = owned.split_off(owned.len() - half);
        owned.truncate(half);
        owned.extend(newest);
    }
    milestone.evidence.task_ids = Some(owned);
}

/// `campaign.currentMilestone` as an index of the ladder, when the ladder has it.
pub(crate) fn current_index(campaign: &Campaign) -> Option<usize> {
    let at = campaign.current_milestone;
    let index = at as usize;
    (at >= 0.0 && at.fract() == 0.0 && index < campaign.milestones.len()).then_some(index)
}

pub(crate) fn current_milestone(campaign: &Campaign) -> Option<&CampaignMilestone> {
    current_index(campaign).and_then(|at| campaign.milestones.get(at))
}

pub(crate) fn current_milestone_mut(campaign: &mut Campaign) -> Option<&mut CampaignMilestone> {
    current_index(campaign).and_then(|at| campaign.milestones.get_mut(at))
}

/// Where the milestone a caller holds stands. The original holds the object; the port names it by
/// id, and only a damaged ladder holds one id twice: then the current one is the one held, as the
/// original's settle flow takes it, and otherwise the first.
pub(crate) fn held_index(campaign: &Campaign, id: &str) -> Option<usize> {
    current_index(campaign)
        .filter(|&at| campaign.milestones.get(at).is_some_and(|m| m.spec.id == id))
        .or_else(|| campaign.milestones.iter().position(|m| m.spec.id == id))
}

pub(crate) fn held<'a>(campaign: &'a Campaign, id: &str) -> Option<&'a CampaignMilestone> {
    held_index(campaign, id).and_then(|at| campaign.milestones.get(at))
}

pub(crate) fn held_mut<'a>(
    campaign: &'a mut Campaign,
    id: &str,
) -> Option<&'a mut CampaignMilestone> {
    held_index(campaign, id).and_then(|at| campaign.milestones.get_mut(at))
}

fn generation(campaign: &Campaign) -> f64 {
    campaign.stop_generation.unwrap_or(0.0)
}

fn revision(campaign: &Campaign) -> f64 {
    campaign.gdd_revision.unwrap_or(0.0)
}

fn sync_rows(campaign: &mut StoredCampaign) {
    let campaign = &mut campaign.campaign;
    if let Some(ledger) = &campaign.requirements {
        sync_requirement_ids(&mut campaign.milestones, &ledger.rows);
    }
}

impl CampaignManager {
    /// Re-point the current work item at the lineage's live task id.
    pub(crate) fn adopt_task(&self, campaign: &CampaignCell, task_id: &str) -> Result<(), Error> {
        let drafting = campaign.with(|c| c.state == CampaignState::DraftingGdd);
        if drafting {
            let same = campaign.with(|c| c.draft_task_id.as_deref() == Some(task_id));
            if same {
                return Ok(());
            }
            campaign.with(|c| c.draft_task_id = Some(task_id.to_owned()));
        } else {
            let other = campaign.with(|c| {
                current_milestone(c).is_some_and(|m| m.evidence.task_id.as_deref() != Some(task_id))
            });
            if !other {
                return Ok(());
            }
            let root = self.lineage_root_of(task_id);
            campaign.with(|c| {
                if let Some(milestone) = current_milestone_mut(c) {
                    milestone.evidence.task_id = Some(task_id.to_owned());
                    remember_owned_task(milestone, &root);
                }
            });
            // A retry is a new attempt at proof: the freshness clock moves to when that
            // attempt began, not to when this coordinator noticed it.
            let adopted = self.task_manager.get_status(task_id)?;
            let started = adopted.map_or_else(date_now, |task| task.created_at);
            campaign.with(|c| {
                if let Some(milestone) = current_milestone_mut(c) {
                    milestone.evidence.attempt_started_at_ms = Some(started);
                }
            });
        }
        self.persist(campaign, false)?;
        Ok(())
    }

    /// A person's recorded stop, carried out. Nothing is announced when the save is refused.
    pub(crate) async fn land_recorded_stop(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let title = campaign.with(|c| {
            let title = current_milestone_mut(c).map(|milestone| {
                if milestone.status != MilestoneStatus::Green {
                    milestone.status = MilestoneStatus::Failed;
                }
                milestone.spec.title.clone()
            });
            let title = title.unwrap_or_else(|| "The campaign's current work".into());
            c.state = CampaignState::Failed;
            c.auto_revive_at = None;
            c.last_error = Some(joined(&[
                "NOT DELIVERED — ".into(),
                title.clone(),
                " was cancelled".into(),
            ]));
            // NOTHING IS OWED: a person's stop is answered by its own line below.
            c.delivery.delivery_reported = Some(true);
            title
        });
        if !self.persist(campaign, false)? {
            return Ok(());
        }
        self.cancel_live_lineages(campaign, "a sprint of this campaign was cancelled", false)?;
        let id = campaign.with(|c| c.id.clone());
        info(
            "Campaign stopped: a recorded stop was carried out",
            [("id", id.into())],
        );
        let line = joined(&[
            "🛑 **".into(),
            title,
            "** was cancelled, so the campaign stops here. Reply **kampanya devam** to start it again.".into(),
        ]);
        self.tell(campaign, line).await;
        Ok(())
    }

    /// Is this copy still the campaign the STORE describes?
    pub(crate) fn generation_is_current(&self, campaign: &CampaignCell) -> Result<bool, Error> {
        let (id, mine) = campaign.with(|c| (c.id.clone(), generation(c)));
        let stored = self.storage.get(&id)?;
        Ok(stored.is_none_or(|stored| generation(&stored) <= mine))
    }

    /// `false`: the save was refused. `ledger_cleared` is a copy dropping its requirement
    /// ledger on purpose; without it a copy that holds none keeps the stored one.
    pub(crate) fn persist(
        &self,
        campaign: &CampaignCell,
        ledger_cleared: bool,
    ) -> Result<bool, Error> {
        let saved = campaign.with(|c| self.merge_and_save(c, ledger_cleared))?;
        if saved {
            // Only what was actually SAVED becomes history.
            self.call_record_campaign_history(campaign)?;
        }
        Ok(saved)
    }

    fn merge_and_save(
        &self,
        campaign: &mut StoredCampaign,
        ledger_cleared: bool,
    ) -> Result<bool, Error> {
        campaign.updated_at = date_now();
        // A SAVE FROM AN EARLIER GENERATION IS HISTORY, not an update.
        let before = self.storage.get(&campaign.id)?;
        // A NEWER APPROVED DOCUMENT IS NOT OVERWRITTEN BY AN OLDER COPY.
        if let Some(before) = before.as_ref().filter(|b| revision(b) > revision(campaign)) {
            campaign.gdd_text = before.gdd_text.clone();
            campaign.gdd_sha256 = before.gdd_sha256.clone();
            campaign.gdd_revision = before.gdd_revision;
            campaign.gdd_path = before.gdd_path.clone();
            // …AND THE ROWS READ FROM IT.
            let held = campaign
                .requirements
                .as_ref()
                .map_or(0.0, |r| r.gdd_revision);
            if before
                .requirements
                .as_ref()
                .is_some_and(|r| r.gdd_revision > held)
            {
                campaign.requirements = before.requirements.clone();
                campaign.raw.requirements = before.raw.requirements.clone();
                sync_rows(campaign);
            }
        }
        // …NOR A LEDGER BY A COPY READ BEFORE IT WAS BUILT.
        if let Some(before) = before.as_ref().filter(|b| b.requirements.is_some())
            && campaign.requirements.is_none()
            && !ledger_cleared
        {
            campaign.requirements = before.requirements.clone();
            campaign.raw.requirements = before.raw.requirements.clone();
            campaign.requirements_unreadable = None;
            sync_rows(campaign);
        }
        if let Some(before) = before.as_ref()
            && generation(before) > generation(campaign)
        {
            warn(
                "Refused a campaign save from an earlier generation",
                [
                    ("id", campaign.id.as_str().into()),
                    ("writing", generation(campaign).into()),
                    ("stored", generation(before).into()),
                ],
            );
            return Ok(false);
        }
        // A PERSON'S WAIVER OUTLIVES A COPY READ BEFORE IT.
        carry_waivers(
            before.as_ref().and_then(|b| b.requirements.as_ref()),
            &mut campaign.campaign,
        )?;
        if campaign.stop_requested_at.is_none() {
            let stored = self.storage.get(&campaign.id)?;
            if let Some(stored) = stored.filter(|s| generation(s) == generation(campaign))
                && let Some(at) = stored.stop_requested_at
            {
                campaign.stop_requested_at = Some(at);
                info(
                    "Carried a stop order forward over a stale save",
                    [
                        ("id", campaign.id.as_str().into()),
                        ("stopRequestedAt", at.into()),
                    ],
                );
            }
        }
        self.storage.save(campaign)?;
        Ok(true)
    }
}

/// The parts of a template string, one after the other.
pub(crate) fn joined(parts: &[JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}
