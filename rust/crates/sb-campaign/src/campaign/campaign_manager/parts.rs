//! Every call this part makes into the other parts of the class, one `call_` each. An async
//! one is started by the call, as calling an async method is. With `test-hooks` a test may
//! stand in for the other parts here; a product build has the direct call only.

use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{Task, start};

use super::stubs_cam4::LedgerOutcome;
use super::stubs_cam5::{Amended, NamedGdd};
use super::{CampaignCell, CampaignManager};
use crate::Error;

use sb_acceptance::campaign::requirement_ledger::LedgerReadOptions;

/// The work `enqueueSettle` is handed.
pub type SettleWork = Box<dyn FnOnce() -> LocalFuture<'static, Result<(), AppError>>>;

/// The other parts, as a test stands in for them.
#[cfg(any(test, feature = "test-hooks"))]
#[async_trait::async_trait(?Send)]
pub trait OtherParts {
    fn submit_current_milestone(
        &self,
        campaign: &CampaignCell,
        count_attempt: Option<bool>,
    ) -> Result<(), Error>;
    fn enqueue_settle(&self, campaign_id: &str, work: SettleWork);
    async fn handle_task_settled(
        &self,
        task_id: &str,
        status: TaskStatus,
        output: &JsString,
    ) -> Result<(), Error>;
    async fn on_draft_settled(
        &self,
        campaign: &CampaignCell,
        status: TaskStatus,
        output: &JsString,
    ) -> Result<(), Error>;
    async fn on_milestone_outcome(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: &JsString,
        count_attempt: bool,
    ) -> Result<(), Error>;
    async fn project_revision(&self) -> Result<String, Error>;
    async fn ensure_ledger(&self, campaign: &CampaignCell) -> Result<LedgerOutcome, Error>;
    fn ensure_ledger_read(&self, campaign: &CampaignCell) -> Result<LedgerOutcome, Error>;
    async fn complete_ledger_pass_after_submit(&self, campaign_id: &str) -> Result<(), Error>;
    fn ledger_options(&self, campaign: &CampaignCell) -> Result<LedgerReadOptions, Error>;
    fn amend_approved_gdd(&self, campaign_id: &str) -> Result<Option<Amended>, Error>;
    async fn gather_independent_review(&self, campaign: &CampaignCell) -> Result<(), Error>;
    async fn build_delivery_report(
        &self,
        campaign: &CampaignCell,
        negative_controls: bool,
    ) -> Result<JsString, Error>;
    fn find_newest_gdd_path(&self, written_since: Option<f64>) -> Result<Option<String>, Error>;
    fn read_named_gdd(&self, named: &str) -> Result<NamedGdd, Error>;
    fn persist_supplied_gdd(
        &self,
        gdd_text: &JsString,
        source_name: &JsString,
        held: Option<bool>,
    ) -> Result<Option<String>, Error>;
    fn record_campaign_history(&self, campaign: &CampaignCell) -> Result<(), Error>;
}

/// `return` what the stand-in answers, when a test installed one.
macro_rules! stand_in {
    ($manager:expr, $call:ident($($arg:expr),*)) => {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = $manager.other_parts() {
            return parts.$call($($arg),*);
        }
    };
}

macro_rules! stand_in_async {
    ($manager:expr, $call:ident($($arg:expr),*)) => {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(parts) = $manager.other_parts() {
            return parts.$call($($arg),*).await;
        }
    };
}

impl CampaignManager {
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_other_parts(&self, parts: std::rc::Rc<dyn OtherParts>) {
        *self.hooks.other_parts.borrow_mut() = Some(parts);
    }

    #[cfg(any(test, feature = "test-hooks"))]
    fn other_parts(&self) -> Option<std::rc::Rc<dyn OtherParts>> {
        self.hooks.other_parts.borrow().clone()
    }

    pub(crate) fn call_submit_current_milestone(
        &self,
        campaign: &CampaignCell,
        count_attempt: Option<bool>,
    ) -> Result<(), Error> {
        stand_in!(self, submit_current_milestone(campaign, count_attempt));
        self.submit_current_milestone(campaign, count_attempt)
    }

    pub(crate) fn call_enqueue_settle(&self, campaign_id: &str, work: SettleWork) {
        stand_in!(self, enqueue_settle(campaign_id, work));
        self.enqueue_settle(campaign_id, work)
    }

    pub(crate) fn call_handle_task_settled(
        &self,
        task_id: String,
        status: TaskStatus,
        output: JsString,
    ) -> Task<Result<(), Error>> {
        let this = self.rc();
        start(async move {
            stand_in_async!(this, handle_task_settled(&task_id, status, &output));
            this.handle_task_settled(task_id, status, output).await
        })
    }

    pub(crate) fn call_on_draft_settled(
        &self,
        campaign: &CampaignCell,
        status: TaskStatus,
        output: JsString,
    ) -> Task<Result<(), Error>> {
        let (this, campaign) = (self.rc(), campaign.clone());
        start(async move {
            stand_in_async!(this, on_draft_settled(&campaign, status, &output));
            this.on_draft_settled(&campaign, status, output).await
        })
    }

    pub(crate) fn call_on_milestone_outcome(
        &self,
        campaign: &CampaignCell,
        milestone_id: String,
        status: TaskStatus,
        output: JsString,
        count_attempt: bool,
    ) -> Task<Result<(), Error>> {
        let (this, campaign) = (self.rc(), campaign.clone());
        start(async move {
            stand_in_async!(
                this,
                on_milestone_outcome(&campaign, &milestone_id, status, &output, count_attempt)
            );
            this.on_milestone_outcome(&campaign, &milestone_id, status, output, count_attempt)
                .await
        })
    }

    pub(crate) fn call_project_revision(&self) -> Task<Result<String, Error>> {
        let this = self.rc();
        start(async move {
            stand_in_async!(this, project_revision());
            this.project_revision().await
        })
    }

    pub(crate) fn call_ensure_ledger(
        &self,
        campaign: &CampaignCell,
    ) -> Task<Result<LedgerOutcome, Error>> {
        let (this, campaign) = (self.rc(), campaign.clone());
        start(async move {
            stand_in_async!(this, ensure_ledger(&campaign));
            this.ensure_ledger(&campaign).await
        })
    }

    pub(crate) fn call_ensure_ledger_read(
        &self,
        campaign: &CampaignCell,
    ) -> Result<LedgerOutcome, Error> {
        stand_in!(self, ensure_ledger_read(campaign));
        self.ensure_ledger_read(campaign)
    }

    pub(crate) fn call_complete_ledger_pass_after_submit(
        &self,
        campaign_id: String,
    ) -> Task<Result<(), Error>> {
        let this = self.rc();
        start(async move {
            stand_in_async!(this, complete_ledger_pass_after_submit(&campaign_id));
            this.complete_ledger_pass_after_submit(&campaign_id).await
        })
    }

    pub(crate) fn call_ledger_options(
        &self,
        campaign: &CampaignCell,
    ) -> Result<LedgerReadOptions, Error> {
        stand_in!(self, ledger_options(campaign));
        self.ledger_options(campaign)
    }

    pub(crate) fn call_amend_approved_gdd(
        &self,
        campaign_id: &str,
    ) -> Result<Option<Amended>, Error> {
        stand_in!(self, amend_approved_gdd(campaign_id));
        self.amend_approved_gdd(campaign_id)
    }

    pub(crate) fn call_gather_independent_review(
        &self,
        campaign: &CampaignCell,
    ) -> Task<Result<(), Error>> {
        let (this, campaign) = (self.rc(), campaign.clone());
        start(async move {
            stand_in_async!(this, gather_independent_review(&campaign));
            this.gather_independent_review(&campaign).await.map(drop)
        })
    }

    pub(crate) async fn call_build_delivery_report(
        &self,
        campaign: &CampaignCell,
        negative_controls: bool,
    ) -> Result<JsString, Error> {
        stand_in_async!(self, build_delivery_report(campaign, negative_controls));
        self.build_delivery_report(campaign, negative_controls)
            .await
    }

    pub(crate) fn call_find_newest_gdd_path(
        &self,
        written_since: Option<f64>,
    ) -> Result<Option<String>, Error> {
        stand_in!(self, find_newest_gdd_path(written_since));
        self.find_newest_gdd_path(written_since)
    }

    pub(crate) fn call_read_named_gdd(&self, named: &str) -> Result<NamedGdd, Error> {
        stand_in!(self, read_named_gdd(named));
        self.read_named_gdd(named)
    }

    pub(crate) fn call_persist_supplied_gdd(
        &self,
        gdd_text: &JsString,
        source_name: &JsString,
        held: Option<bool>,
    ) -> Result<Option<String>, Error> {
        stand_in!(self, persist_supplied_gdd(gdd_text, source_name, held));
        self.persist_supplied_gdd(gdd_text, source_name, held)
    }

    pub(crate) fn call_record_campaign_history(
        &self,
        campaign: &CampaignCell,
    ) -> Result<(), Error> {
        stand_in!(self, record_campaign_history(campaign));
        self.record_campaign_history(campaign)
    }
}
