//! The class itself: its options, every field, construction, shutdown and the status reads.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};

use sb_acceptance::campaign::campaign_status::{
    BuildCampaignStatusOptions, CampaignStatusSnapshot, ScopeGateWiring, build_campaign_status,
};
use sb_acceptance::campaign::campaign_storage::{CampaignStorage, StorageError, StoredCampaign};
use sb_acceptance::campaign::delivery_package::{DeliveryError, DeliveryPackageStore};
use sb_acceptance::campaign::device_run::DeviceInstaller;
use sb_acceptance::campaign::evidence_ledger::EvidenceLedger;
use sb_acceptance::campaign::scope_types::{
    AcceptanceAuthorLike, AcceptanceSuiteRunner, DEFAULT_SCOPE_GATE_MODE, ScopeGateMode,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;
use sb_contracts::tasks::types::{TaskCommand, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::{Meta, get_logger_safe};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;
use sb_records::history::project_history_recorder::ProjectHistoryRecorder;
use sb_rt::{AbortController, AbortReason, Task};
use sb_sqlite::Db;
use sb_unity::agents::style::style_analysis::StyleAnalysis;

use super::planning::CampaignPlanning;
use super::project_repo::same_project_root;
use super::scope_service::CompileVerdict;
use super::settle::budget_tasks;
use super::tasks::SETTLE_EVENTS;
use super::tasks::Tasks;
use super::{CampaignCell, CampaignMessenger};
use crate::Error;
use crate::campaign::campaign_budget_wait::BudgetTasks;

/// `verifyCompile(projectRoot, evidenceRunId?)`.
pub type VerifyCompile =
    Rc<dyn Fn(String, Option<String>) -> LocalFuture<'static, Result<CompileVerdict, AppError>>>;
/// `buildPlayer(projectRoot, target?, evidenceRunId?)`.
pub type BuildPlayer = Rc<
    dyn Fn(
        String,
        Option<String>,
        Option<String>,
    ) -> LocalFuture<'static, Result<PlayerBuildEvidence, AppError>>,
>;

/// What a suite or player run answers: the producer's receipt and its own sentence.
#[derive(Clone, Debug, Default)]
pub struct RunAnswer {
    pub receipt: Option<JsString>,
    pub detail: Option<JsString>,
}

/// `runPlaymodeSuite(projectRoot, evidenceRunId)`; `None` where the runner answers nothing.
pub type RunPlaymodeSuite =
    Rc<dyn Fn(String, String) -> LocalFuture<'static, Result<Option<RunAnswer>, AppError>>>;

/// The `dispatch` of a player run.
#[derive(Clone, Debug)]
pub struct PlayerDispatch {
    pub run_id: String,
    pub target: Option<String>,
}

/// What a player run threw, with the receipt it sent with its failure (`ProducerFailure`).
#[derive(Clone, Debug)]
pub struct PlayerFailure {
    pub error: AppError,
    pub receipt: Option<JsString>,
}

impl From<AppError> for PlayerFailure {
    fn from(error: AppError) -> Self {
        Self {
            error,
            receipt: None,
        }
    }
}

/// `runPlayer(projectRoot, artifactPath, spec?, dispatch?)`.
pub type RunPlayer = Rc<
    dyn Fn(
        String,
        JsString,
        Option<PlayerRunSpec>,
        Option<PlayerDispatch>,
    ) -> LocalFuture<'static, Result<Option<RunAnswer>, PlayerFailure>>,
>;
/// `attach(chatId, attachment)`.
pub type Attach = Rc<dyn Fn(String, Attachment) -> LocalFuture<'static, Result<(), AppError>>>;
/// `independentReviewer({ projectRoot, prompt })`.
pub type IndependentReviewer =
    Rc<dyn Fn(String, JsString) -> LocalFuture<'static, Result<SecondOpinion, AppError>>>;
/// `campaignSpend(campaignId)`: total USD and the number of entries.
pub type CampaignSpendReader = Rc<dyn Fn(&str) -> Result<Option<CampaignSpend>, AppError>>;

#[derive(Clone, Copy, Debug)]
pub struct CampaignSpend {
    pub total_usd: f64,
    pub entries: f64,
}

/// A provider that claims vision on its own capabilities, and its name.
#[derive(Clone)]
pub struct VisionProvider {
    pub provider: Rc<dyn IAIProvider>,
    pub name: String,
}

/// May this chat caller use the command's power? A refused caller is told why, and the promise
/// resolves true.
pub type CampaignCommandGate = Rc<
    dyn Fn(CommandCaller, TaskCommand, Vec<String>) -> LocalFuture<'static, Result<bool, AppError>>,
>;

#[derive(Clone, Debug)]
pub struct CommandCaller {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub channel_type: Option<String>,
}

pub struct CampaignManagerOptions {
    pub storage: Rc<CampaignStorage>,
    pub planner: Rc<dyn CampaignPlanning>,
    pub implementation_revive_delay_ms: Option<f64>,
    pub vision_provider: Option<VisionProvider>,
    pub task_manager: Tasks,
    pub messenger: CampaignMessenger,
    pub project_root: String,
    pub verify_compile: Option<VerifyCompile>,
    pub receipts_expected: Option<bool>,
    pub build_player: Option<BuildPlayer>,
    pub run_playmode_suite: Option<RunPlaymodeSuite>,
    pub delivery_resume_delay_ms: Option<f64>,
    pub run_player: Option<RunPlayer>,
    pub device_installer: Option<Rc<dyn DeviceInstaller>>,
    pub attach: Option<Attach>,
    pub independent_reviewer: Option<IndependentReviewer>,
    pub max_milestone_attempts: Option<f64>,
    pub max_draft_attempts: Option<f64>,
    pub approval_timeout_ms: Option<f64>,
    pub retry_adoption_grace_ms: Option<f64>,
    pub completed_settle_delay_ms: Option<f64>,
    pub milestone_time_box_ms: Option<f64>,
    pub project_lock_timeout_ms: Option<f64>,
    pub style_analysis: Option<Rc<StyleAnalysis>>,
    pub acceptance_author: Option<Rc<dyn AcceptanceAuthorLike>>,
    pub run_acceptance_suite: Option<AcceptanceSuiteRunner>,
    pub scope_gate_mode: Option<ScopeGateMode>,
    pub max_requirement_rows: Option<f64>,
    /// The process-wide provider health registry the outage reads ask.
    pub health: ProviderHealthRegistry,
    /// The environment `homedir()` reads.
    pub env: Env,
    /// What the per-project stores (evidence ledger, delivery packages) are opened on.
    pub db: Db,
    /// `Math.random` of the campaign id.
    pub random: Rc<dyn Fn() -> f64>,
}

/// What `projectFingerprint` remembered of one file.
#[derive(Clone, Debug)]
pub struct FingerprintEntry {
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub digest: String,
    pub settled: bool,
}

/// A store opened on first use: never asked for, open, or `null` (could not open, or closed).
pub type Lazy<T> = RefCell<Option<Option<Rc<T>>>>;

pub struct CampaignManager {
    pub(crate) this: Weak<CampaignManager>,
    pub(crate) command_gate: RefCell<Option<CampaignCommandGate>>,
    pub(crate) storage: Rc<CampaignStorage>,
    pub(crate) planner: Rc<dyn CampaignPlanning>,
    pub(crate) vision_provider: Option<VisionProvider>,
    pub(crate) task_manager: Tasks,
    /// The task manager as `holdForBudget` reads it.
    pub(crate) budget_tasks: Rc<dyn BudgetTasks>,
    pub(crate) messenger: CampaignMessenger,
    pub(crate) project_root: String,
    pub(crate) verify_compile: Option<VerifyCompile>,
    pub(crate) receipts_expected: bool,
    pub(crate) build_player: Option<BuildPlayer>,
    pub(crate) run_playmode_suite: Option<RunPlaymodeSuite>,
    pub(crate) delivery_resume_delay_ms: f64,
    pub(crate) implementation_revive_delay_ms: f64,
    pub(crate) run_player: Option<RunPlayer>,
    pub(crate) device_installer: Option<Rc<dyn DeviceInstaller>>,
    pub(crate) attach: Option<Attach>,
    pub(crate) independent_reviewer: Option<IndependentReviewer>,
    pub(crate) max_milestone_attempts: f64,
    pub(crate) max_draft_attempts: f64,
    pub(crate) approval_timeout_ms: f64,
    pub(crate) retry_adoption_grace_ms: f64,
    pub(crate) completed_settle_delay_ms: f64,
    pub(crate) milestone_time_box_ms: f64,
    pub(crate) project_lock_timeout_ms: f64,
    pub(crate) style_analysis: Option<Rc<StyleAnalysis>>,
    pub(crate) acceptance_author: Option<Rc<dyn AcceptanceAuthorLike>>,
    pub(crate) run_acceptance_suite: Option<AcceptanceSuiteRunner>,
    pub(crate) scope_gate_mode: ScopeGateMode,
    pub(crate) max_requirement_rows: Option<f64>,
    pub(crate) health: ProviderHealthRegistry,
    pub(crate) env: Env,
    pub(crate) db: Db,
    pub(crate) random: Rc<dyn Fn() -> f64>,
    pub(crate) events_attached: Cell<bool>,
    pub(crate) disposed: Cell<bool>,
    pub(crate) task_event_listeners: RefCell<Vec<(&'static str, u64)>>,
    /// The probes `dispose` waits for, by the order they started.
    pub(crate) running_probes: RefCell<BTreeMap<u64, Task<()>>>,
    pub(crate) next_probe: Cell<u64>,
    pub(crate) stop_reads: AbortController,
    /// Per-campaign settlement serialization.
    pub(crate) settle_chains: RefCell<HashMap<String, Task<()>>>,
    pub(crate) fingerprint_bytes: RefCell<HashMap<String, FingerprintEntry>>,
    pub(crate) evidence_ledger: Lazy<EvidenceLedger>,
    pub(crate) delivery_packages: Lazy<DeliveryPackageStore>,
    pub(crate) package_store_note: RefCell<Option<String>>,
    pub(crate) campaign_spend: RefCell<Option<CampaignSpendReader>>,
    pub(crate) project_history: RefCell<Option<ProjectHistoryRecorder>>,
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) hooks: TestHooks,
}

/// What a test puts in the place of the manager's own methods and measurements.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Default)]
pub(crate) struct TestHooks {
    /// The methods of the other parts of the class.
    pub(crate) other_parts: RefCell<Option<Rc<dyn super::parts::OtherParts>>>,
    /// What part 3 calls in part 4.
    pub(crate) part3: RefCell<Option<Rc<dyn super::part3_calls::Part3Others>>>,
    /// What part 4 calls in part 3.
    pub(crate) cam4: RefCell<Option<Rc<dyn super::delivery::Cam4Parts>>>,
    /// `measurePlaceholderArt`: `(sprites, placeholders)`.
    pub(crate) placeholder_art: RefCell<Option<ArtProbe>>,
    /// `measureDeliveryStructure`: the refusal and the lines.
    pub(crate) structure: RefCell<Option<StructureProbe>>,
}

#[cfg(any(test, feature = "test-hooks"))]
pub(crate) type ArtProbe = Rc<dyn Fn() -> (f64, f64)>;

#[cfg(any(test, feature = "test-hooks"))]
pub(crate) type StructureProbe =
    Rc<dyn Fn(&sb_acceptance::campaign::model::Campaign) -> (Option<String>, Vec<String>)>;

impl CampaignManager {
    pub fn new(options: CampaignManagerOptions) -> Rc<Self> {
        Rc::new_cyclic(|this| CampaignManager {
            this: this.clone(),
            command_gate: RefCell::new(None),
            storage: options.storage,
            planner: options.planner,
            vision_provider: options.vision_provider,
            budget_tasks: budget_tasks(&options.task_manager),
            task_manager: options.task_manager,
            messenger: options.messenger,
            project_root: options.project_root,
            verify_compile: options.verify_compile,
            receipts_expected: options.receipts_expected == Some(true),
            build_player: options.build_player,
            run_playmode_suite: options.run_playmode_suite,
            delivery_resume_delay_ms: options.delivery_resume_delay_ms.unwrap_or(15.0 * 60_000.0),
            implementation_revive_delay_ms: options
                .implementation_revive_delay_ms
                .unwrap_or(super::revive_scheduler::IMPLEMENTATION_REVIVE_DELAY_MS),
            run_player: options.run_player,
            attach: options.attach,
            device_installer: options.device_installer,
            independent_reviewer: options.independent_reviewer,
            max_milestone_attempts: options.max_milestone_attempts.unwrap_or(2.0),
            max_draft_attempts: options.max_draft_attempts.unwrap_or(3.0),
            approval_timeout_ms: options
                .approval_timeout_ms
                .unwrap_or(APPROVAL_GATE_TIMEOUT_MS),
            retry_adoption_grace_ms: options
                .retry_adoption_grace_ms
                .unwrap_or(RETRY_ADOPTION_GRACE_MS),
            completed_settle_delay_ms: options.completed_settle_delay_ms.unwrap_or(5_000.0),
            milestone_time_box_ms: options
                .milestone_time_box_ms
                .unwrap_or(6.0 * 60.0 * 60_000.0),
            project_lock_timeout_ms: options.project_lock_timeout_ms.unwrap_or(60_000.0),
            style_analysis: options.style_analysis,
            acceptance_author: options.acceptance_author,
            run_acceptance_suite: options.run_acceptance_suite,
            scope_gate_mode: options.scope_gate_mode.unwrap_or(DEFAULT_SCOPE_GATE_MODE),
            max_requirement_rows: options.max_requirement_rows,
            health: options.health,
            env: options.env,
            db: options.db,
            random: options.random,
            events_attached: Cell::new(false),
            disposed: Cell::new(false),
            task_event_listeners: RefCell::default(),
            running_probes: RefCell::default(),
            next_probe: Cell::new(0),
            stop_reads: AbortController::new(),
            settle_chains: RefCell::default(),
            fingerprint_bytes: RefCell::default(),
            evidence_ledger: RefCell::new(None),
            delivery_packages: RefCell::new(None),
            package_store_note: RefCell::new(None),
            campaign_spend: RefCell::new(None),
            project_history: RefCell::new(None),
            #[cfg(any(test, feature = "test-hooks"))]
            hooks: TestHooks::default(),
        })
    }

    /// The handle a timer, a listener or a detached call keeps.
    pub(crate) fn rc(&self) -> Rc<CampaignManager> {
        // A method runs only while the `Rc` that `new` handed out is alive.
        match self.this.upgrade() {
            Some(this) => this,
            None => unreachable!("the campaign manager is used after its last handle"),
        }
    }
}

/// How long a settled-badly milestone waits before the campaign reacts.
pub const RETRY_ADOPTION_GRACE_MS: f64 = 90_000.0;

/// How long an unanswered GDD approval gate holds the chat and the project slot.
pub const APPROVAL_GATE_TIMEOUT_MS: f64 = 72.0 * 60.0 * 60_000.0;

fn meta<const N: usize>(entries: [(&str, Value); N]) -> Meta {
    let mut meta = Meta::new();
    for (key, value) in entries {
        meta.insert(key, value);
    }
    meta
}

/// `getLoggerSafe().warn(message, meta)`; a logger that cannot write is not the campaign's.
pub(crate) fn warn<const N: usize>(message: &str, entries: [(&str, Value); N]) {
    let _ = get_logger_safe().warn(message, Some(meta(entries)));
}

/// `getLoggerSafe().info(message, meta)`.
pub(crate) fn info<const N: usize>(message: &str, entries: [(&str, Value); N]) {
    let _ = get_logger_safe().info(message, Some(meta(entries)));
}

impl CampaignManager {
    /// Whether a stored campaign is THIS project's: one database can hold another project's.
    pub(crate) fn is_ours(&self, campaign: &StoredCampaign) -> bool {
        same_project_root(&campaign.project_root, &self.project_root)
    }

    pub(crate) fn has_active_here(&self) -> Result<bool, Error> {
        Ok(self.storage.list_active()?.iter().any(|c| self.is_ours(c)))
    }

    pub(crate) fn find_active_for_chat(
        &self,
        chat_id: &str,
    ) -> Result<Option<StoredCampaign>, Error> {
        let ours = |c: &StoredCampaign| self.is_ours(c);
        Ok(self.storage.find_active_for_chat(chat_id, Some(&ours))?)
    }

    pub(crate) fn has_active_for_chat(&self, chat_id: &str) -> Result<bool, Error> {
        Ok(self.find_active_for_chat(chat_id)?.is_some())
    }

    pub(crate) fn find_awaiting_approval(
        &self,
        chat_id: &str,
    ) -> Result<Option<StoredCampaign>, Error> {
        let ours = |c: &StoredCampaign| self.is_ours(c);
        Ok(self.storage.find_awaiting_approval(chat_id, Some(&ours))?)
    }

    pub(crate) fn find_latest_revivable(
        &self,
        chat_id: &str,
    ) -> Result<Option<StoredCampaign>, Error> {
        let ours = |c: &StoredCampaign| self.is_ours(c);
        Ok(self.storage.find_latest_revivable(chat_id, Some(&ours))?)
    }

    pub(crate) fn find_parked_for_chat(
        &self,
        chat_id: &str,
    ) -> Result<Option<StoredCampaign>, Error> {
        let ours = |c: &StoredCampaign| self.is_ours(c);
        Ok(self.storage.find_parked_for_chat(chat_id, Some(&ours))?)
    }

    /// What the scope gate runs with: a dependency never passed is visible as absent.
    pub fn scope_gate_wiring(&self) -> ScopeGateWiring {
        ScopeGateWiring {
            mode: self.scope_gate_mode,
            writer: self.acceptance_author.as_ref().map(|a| a.describe()),
            runner: self.run_acceptance_suite.is_some(),
        }
    }

    /// Subscribe to task lifecycle events. Idempotent.
    pub fn attach_events(&self) {
        if self.events_attached.get() || self.disposed.get() {
            return;
        }
        self.events_attached.set(true);
        for (event, status) in SETTLE_EVENTS {
            let manager = self.this.clone();
            let listener = Box::new(move |task_id: &str, output: &JsString| {
                let Some(this) = manager.upgrade() else {
                    return Ok(());
                };
                let output = if status == TaskStatus::Cancelled {
                    "cancelled".into()
                } else {
                    output.clone()
                };
                let settled = this.call_handle_task_settled(task_id.to_owned(), status, output);
                sb_rt::detach("handleTaskSettled", async move {
                    settled.await.map_err(|e| sb_rt::Thrown(e.message()))
                });
                Ok(())
            });
            let id = self.task_manager.on(event, listener);
            self.task_event_listeners.borrow_mut().push((event, id));
        }
    }

    /// Shutdown: stop reacting to task events, then close the campaign stores. The task ends
    /// once the probes a settle chain left running in the project have exited.
    pub fn dispose(&self) -> Result<Task<()>, Error> {
        if !self.disposed.replace(true) {
            self.stop_reads.abort(AbortReason::Aborted);
            let listeners = std::mem::take(&mut *self.task_event_listeners.borrow_mut());
            for (event, id) in listeners {
                self.task_manager.off(event, id);
            }
            self.events_attached.set(false);
            self.close_project_stores()?;
            self.storage.close()?;
        }
        let running: Vec<Task<()>> = self.running_probes.borrow().values().cloned().collect();
        Ok(sb_rt::start(async move {
            // `allSettled(…).then(…)` resolves after a turn even with nothing running.
            sb_rt::yield_now().await;
            for probe in running {
                probe.await;
            }
        }))
    }

    /// Start a probe `dispose` waits for; once disposed, none starts.
    pub(crate) fn probe<T, F>(&self, start: F) -> Result<Task<T>, Error>
    where
        T: Clone + 'static,
        F: std::future::Future<Output = T> + 'static,
    {
        if self.disposed.get() {
            return Err(Error::new("the campaign manager is disposed"));
        }
        let running = sb_rt::start(start);
        let id = self.next_probe.get();
        self.next_probe.set(id + 1);
        let (this, watched) = (self.rc(), running.clone());
        let settled = sb_rt::start(async move {
            watched.await;
            this.running_probes.borrow_mut().remove(&id);
        });
        if !settled.is_settled() {
            self.running_probes.borrow_mut().insert(id, settled);
        }
        Ok(running)
    }

    /// Close the per-project databases this manager opened on first use. Both are left
    /// `null`, so nothing reopens them after shutdown.
    fn close_project_stores(&self) -> Result<(), Error> {
        if let Some(Some(store)) = self.delivery_packages.borrow().as_ref() {
            store.close().map_err(|e| match e {
                DeliveryError::Js(js) => Error::Js(js),
                DeliveryError::Db(db) => Error::from(StorageError::Db(db)),
            })?;
        }
        *self.delivery_packages.borrow_mut() = Some(None);
        if let Some(Some(ledger)) = self.evidence_ledger.borrow().as_ref() {
            ledger
                .close()
                .map_err(|e| Error::from(StorageError::Db(e)))?;
        }
        *self.evidence_ledger.borrow_mut() = Some(None);
        Ok(())
    }

    /// The campaign a status surface should describe: the active one on this chat, else any
    /// active one on this project, else the most recent terminal one.
    pub fn find_for_status(&self, chat_id: Option<&str>) -> Result<Option<StoredCampaign>, Error> {
        let mut active = self.storage.list_active()?;
        active.retain(|c| self.is_ours(c));
        if let Some(chat_id) = chat_id.filter(|c| !c.is_empty())
            && let Some(at) = active.iter().position(|c| c.chat_id == chat_id)
        {
            return Ok(Some(active.swap_remove(at)));
        }
        if !active.is_empty() {
            return Ok(newest(active));
        }
        // A failed one too; -1: no limit.
        let mut terminal = self.storage.list_recent_terminal(Some(-1.0), true)?;
        terminal.retain(|c| self.is_ours(c));
        Ok(newest(terminal))
    }

    /// Measured status of the campaign `find_for_status` picks.
    pub fn describe_status(
        &self,
        chat_id: Option<&str>,
    ) -> Result<Option<CampaignStatusSnapshot>, Error> {
        let Some(campaign) = self.find_for_status(chat_id)? else {
            return Ok(None);
        };
        let thrown = RefCell::new(None);
        let get_task = |task_id: &str| {
            self.task_manager.get_status(task_id).unwrap_or_else(|e| {
                thrown.borrow_mut().get_or_insert(e);
                None
            })
        };
        let list_tasks = |chat: &str| {
            self.task_manager
                .list_tasks(chat, 20.0)
                .unwrap_or_else(|e| {
                    thrown.borrow_mut().get_or_insert(e);
                    Vec::new()
                })
        };
        let snapshot = build_campaign_status(
            &campaign,
            &BuildCampaignStatusOptions {
                max_milestone_attempts: self.max_milestone_attempts,
                milestone_time_box_ms: self.milestone_time_box_ms,
                get_task: &get_task,
                list_tasks: &list_tasks,
                scope_gate: Some(self.scope_gate_wiring()),
            },
        );
        match thrown.into_inner() {
            Some(error) => Err(error.into()),
            None => Ok(Some(snapshot)),
        }
    }

    /// Installed by the command handler when it is given this campaign layer.
    pub fn set_command_gate(&self, gate: Option<CampaignCommandGate>) {
        *self.command_gate.borrow_mut() = gate;
    }

    /// Whether the message actually reached the channel. Started at the call.
    pub(crate) fn tell(&self, campaign: &CampaignCell, markdown: JsString) -> Task<bool> {
        let (chat_id, id) = campaign.with(|c| (c.chat_id.clone(), c.id.clone()));
        self.deliver(chat_id, Some(id), markdown)
    }

    /// `tell` for a chat that has no campaign to name.
    pub(crate) fn tell_chat(&self, chat_id: &str, markdown: JsString) -> Task<bool> {
        self.deliver(chat_id.to_owned(), None, markdown)
    }

    fn deliver(&self, chat_id: String, id: Option<String>, markdown: JsString) -> Task<bool> {
        let messenger = self.messenger.clone();
        sb_rt::start(async move {
            match sb_rt::start(messenger(chat_id, markdown)).await {
                Ok(()) => true,
                Err(error) => {
                    warn(
                        "Campaign message delivery failed",
                        [
                            ("id", id.map_or(Value::Undefined, Into::into)),
                            ("error", error.message.into()),
                        ],
                    );
                    false
                }
            }
        })
    }
}

/// The first of the latest `updated_at`.
fn newest(campaigns: Vec<StoredCampaign>) -> Option<StoredCampaign> {
    campaigns.into_iter().reduce(|newest, c| {
        if c.updated_at > newest.updated_at {
            c
        } else {
            newest
        }
    })
}
