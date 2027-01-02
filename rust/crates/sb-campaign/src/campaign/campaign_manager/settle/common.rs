//! Reads and writes of one milestone of a campaign cell, shared by the settle modules.

use crate::campaign::campaign_manager::transition::held;
use std::rc::Rc;

use sb_acceptance::campaign::model::CampaignMilestone;
use sb_contracts::AppError;
use sb_contracts::tasks::types::Task;
use sb_js::JsString;

use super::super::assign::assign_milestone;
use super::super::tasks::Tasks;
use super::super::{CampaignCell, CampaignManager};
use crate::campaign::campaign_budget_wait::BudgetTasks;
use crate::units::{js, sl};

/// Change the milestone `id`; a key it gains is stored in the order of `keys`, which lists
/// every key `work` assigns, `undefined` included, and no other: what a listed key held is gone.
pub(super) fn set<T>(
    campaign: &CampaignCell,
    id: &str,
    keys: &[&str],
    work: impl FnOnce(&mut CampaignMilestone) -> T,
) -> Option<T> {
    campaign.with(|c| assign_milestone(c, id, keys, work))
}

/// The milestone `id` as it stands.
pub(super) fn milestone_of(campaign: &CampaignCell, id: &str) -> Option<CampaignMilestone> {
    campaign.with(|c| held(c, id).cloned())
}

/// `text.slice(0, n)`.
pub(super) fn head(text: &JsString, n: usize) -> JsString {
    js(sl(text.units(), 0, n).to_vec())
}

/// `text.slice(-n)`.
pub(super) fn tail(text: &JsString, n: usize) -> JsString {
    let units = text.units();
    js(sl(units, units.len().saturating_sub(n), units.len()).to_vec())
}

/// The task manager as `holdForBudget` reads it.
struct Lineage(Tasks);

impl BudgetTasks for Lineage {
    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.0.find_latest_lineage_task(task_id)
    }
}

pub(crate) fn budget_tasks(tasks: &Tasks) -> Rc<dyn BudgetTasks> {
    Rc::new(Lineage(tasks.clone()))
}

impl CampaignManager {
    /// `toLocaleTimeString()` of an epoch time, in the host's zone.
    pub(in crate::campaign::campaign_manager) fn locale_time(&self, at: f64) -> String {
        let zone = sb_js::date::host_zone(self.env.get("TZ").map(String::as_str)).zone;
        sb_js::date::to_locale_time_string(at, &zone)
    }
}
