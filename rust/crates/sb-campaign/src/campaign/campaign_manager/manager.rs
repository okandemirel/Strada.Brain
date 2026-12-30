//! The class itself: its options, every field, construction, shutdown and the status reads.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};

use sb_acceptance::campaign::campaign_storage::CampaignStorage;
use sb_acceptance::campaign::delivery_package::DeliveryPackageStore;
use sb_acceptance::campaign::device_run::DeviceInstaller;
use sb_acceptance::campaign::evidence_ledger::EvidenceLedger;
use sb_acceptance::campaign::scope_types::{
    AcceptanceAuthorLike, AcceptanceSuiteRunner, DEFAULT_SCOPE_GATE_MODE, ScopeGateMode,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;
use sb_records::history::project_history_recorder::ProjectHistoryRecorder;
use sb_rt::{AbortController, Task};
use sb_sqlite::Db;
use sb_unity::agents::style::style_analysis::StyleAnalysis;

use super::CampaignMessenger;
use super::planning::CampaignPlanning;
use super::scope_service::CompileVerdict;
use super::tasks::Tasks;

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

/// `runPlayer(projectRoot, artifactPath, spec?, dispatch?)`.
pub type RunPlayer = Rc<
    dyn Fn(
        String,
        JsString,
        Option<PlayerRunSpec>,
        Option<PlayerDispatch>,
    ) -> LocalFuture<'static, Result<Option<RunAnswer>, AppError>>,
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
}

impl CampaignManager {
    pub fn new(options: CampaignManagerOptions) -> Rc<Self> {
        Rc::new_cyclic(|this| CampaignManager {
            this: this.clone(),
            command_gate: RefCell::new(None),
            storage: options.storage,
            planner: options.planner,
            vision_provider: options.vision_provider,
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
