//! The original's whole-manager test files, run against the manager (unit W9-CAMT4): one module
//! per TypeScript file, with the driver they share here.

#![allow(clippy::unwrap_used)]

mod acceptance_in_prompt;
mod attached_design;
mod budget_wait;
mod coarse_clock;
mod compile_gate;
mod design_doc;
mod dispose;
mod entry_point;
mod gdd_discovery;
mod ledger_closure;
mod ledger_lifecycle;
mod prose_only;
mod reconnect;
mod repository_probes;
mod review_gate;
mod revive_words;
mod structure_in_prompt;
mod unattended_question;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use sb_acceptance::campaign::campaign_storage::codec::decode_milestone;
use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::model::{Campaign, CampaignState, DeliveryState};
use sb_acceptance::campaign::types::{MilestoneLadder, MilestonePlan, PlannedLadder};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::planning::CampaignPlanning;
use super::tasks::{CampaignTasks, SettleListener};
use super::{CampaignCell, CampaignManager, CampaignManagerOptions, CampaignMessenger};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

pub(super) fn js(text: &str) -> JsString {
    text.into()
}

pub(super) fn lossy(text: &JsString) -> String {
    text.to_string_lossy()
}

/// A temporary directory of one test.
pub(super) fn temp() -> TempDir {
    TempDir::new().unwrap()
}

pub(super) fn write(path: impl AsRef<Path>, content: &str) {
    let path = path.as_ref();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Runs a test body on the runtime.
pub(super) fn run_test(body: impl Future<Output = ()> + 'static) {
    sb_rt::run(body).unwrap();
}

/// `vi.waitFor`: waits until the state holds, up to 60 s of real time.
pub(super) async fn wait_for(what: &str, mut holds: impl FnMut() -> bool) {
    let started = Instant::now();
    while !holds() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "timed out waiting for {what}"
        );
        sb_rt::sleep(5.0).await;
    }
}

/// `vi.advanceTimersByTimeAsync`, under [`sb_rt::use_virtual_time`].
pub(super) async fn advance(ms: f64) {
    let until = sb_rt::date_now() + ms;
    while sb_rt::date_now() < until {
        sb_rt::sleep((until - sb_rt::date_now()).min(2_147_483_647.0)).await;
    }
}

/// What a test makes the planner answer.
type Resolve = Box<dyn Fn(&JsString, &[JsString]) -> Result<CoverageGaps, Error>>;
/// What a plan was asked with: the text, the path and the gate's mode.
type PlanAsked = (JsString, Option<JsString>, Option<ScopeGateMode>);

#[derive(Default)]
pub(super) struct Planner {
    pub(super) ladder: RefCell<Vec<MilestonePlan>>,
    /// `gddText`, `gddPath`, `styleNote`, `scopeGate` of each plan asked for.
    pub(super) plans: RefCell<Vec<PlanAsked>>,
    pub(super) resolve: RefCell<Option<Resolve>>,
    pub(super) audit: RefCell<Vec<JsString>>,
    /// What `complete` answers; `None`: nothing.
    pub(super) completion: RefCell<JsString>,
}

pub(super) fn plan(title: &str, prompt: &str) -> MilestonePlan {
    MilestonePlan {
        title: title.into(),
        prompt: prompt.into(),
        covered_sections: Vec::new(),
        deliverables: Vec::new(),
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Planner {
    async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        self.plans
            .borrow_mut()
            .push((gdd_text.clone(), gdd_path.cloned(), scope_gate));
        let milestones = self.ladder.borrow().clone();
        Ok(PlannedLadder {
            ladder: MilestoneLadder {
                milestones,
                excluded: Vec::new(),
            },
            uncovered_sections: Vec::new(),
            total_sections: 0.0,
            min_milestones: 1.0,
            max_milestones: 20.0,
        })
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        Ok(self.completion.borrow().clone())
    }

    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        match self.resolve.borrow().as_ref() {
            Some(resolve) => resolve(gdd_text, requirements),
            None => Err(Error::new("no resolver")),
        }
    }

    async fn audit_coverage(
        &self,
        _gdd_text: &JsString,
        _milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        Ok(self.audit.borrow().clone())
    }
}

/// The tests' task managers: rows, the lineage a retry makes and the events a test emits.
#[derive(Default)]
pub(super) struct Tasks {
    pub(super) rows: RefCell<Vec<Task>>,
    /// The prompts submitted, in order.
    pub(super) prompts: RefCell<Vec<JsString>>,
    /// The status a submitted task has.
    pub(super) status: Cell<Option<TaskStatus>>,
    /// `parent` to `child` of each retry.
    children: RefCell<BTreeMap<String, String>>,
    listeners: RefCell<Vec<(u64, &'static str, Rc<SettleListener>)>>,
    next_listener: Cell<u64>,
}

impl Tasks {
    pub(super) fn submitted(&self) -> usize {
        self.prompts.borrow().len()
    }

    pub(super) fn prompt(&self, at: usize) -> String {
        lossy(&self.prompts.borrow()[at])
    }

    pub(super) fn row(&self, id: &str) -> Option<Task> {
        self.rows.borrow().iter().find(|t| t.id == id).cloned()
    }

    pub(super) fn update(&self, id: &str, change: impl FnOnce(&mut Task)) {
        let mut rows = self.rows.borrow_mut();
        change(rows.iter_mut().find(|t| t.id == id).unwrap());
    }

    /// `emit(event, taskId, payload)`.
    pub(super) fn emit(&self, event: &str, task_id: &str, payload: &str) {
        let listeners: Vec<_> = self
            .listeners
            .borrow()
            .iter()
            .filter(|(_, e, _)| *e == event)
            .map(|(.., l)| l.clone())
            .collect();
        for listener in listeners {
            listener(task_id, &payload.into()).unwrap();
        }
    }

    pub(super) fn listener_count(&self, event: &str) -> usize {
        let listeners = self.listeners.borrow();
        listeners.iter().filter(|(_, e, _)| *e == event).count()
    }

    fn parent_of(&self, id: &str) -> Option<String> {
        let children = self.children.borrow();
        children
            .iter()
            .find(|(_, c)| *c == id)
            .map(|(p, _)| p.clone())
    }

    fn make(&self, chat_id: &str, prompt: &JsString) -> Task {
        let id = format!("task_{}", self.rows.borrow().len() + 1);
        let now = sb_rt::date_now();
        let task = Task {
            id,
            chat_id: chat_id.to_owned(),
            channel_type: String::new(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: self.status.get().unwrap_or(TaskStatus::Executing),
            prompt: prompt.clone(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: now,
            updated_at: now,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
            estimated_cost_usd: None,
        };
        self.rows.borrow_mut().push(task.clone());
        self.prompts.borrow_mut().push(prompt.clone());
        task
    }

    /// A run resumed under a new task, as a retry of `id`.
    pub(super) fn retry(&self, id: &str) -> Task {
        let parent = self.row(id).unwrap();
        let child = self.make(&parent.chat_id, &parent.prompt);
        self.children
            .borrow_mut()
            .insert(id.to_owned(), child.id.clone());
        child
    }
}

impl CampaignTasks for Tasks {
    fn submit(
        &self,
        chat_id: &str,
        _channel_type: &str,
        prompt: &JsString,
        options: SubmitOptions,
    ) -> Result<Task, AppError> {
        let task = self.make(chat_id, prompt);
        if let Some(parent) = options.parent_id {
            self.children
                .borrow_mut()
                .insert(parent.to_string(), task.id.clone());
        }
        Ok(task)
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.row(task_id))
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        let mut tip = task_id.to_owned();
        while let Some(child) = self.children.borrow().get(&tip).cloned() {
            tip = child;
        }
        Ok(self.row(&tip))
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        let mut root = None;
        let mut at = task_id.to_owned();
        while let Some(parent) = self.parent_of(&at) {
            root = Some(parent.clone());
            at = parent;
        }
        Ok(root)
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        let mut at = Some(root_id.to_owned());
        while let Some(id) = at {
            if id == task_id {
                return Ok(true);
            }
            at = self.children.borrow().get(&id).cloned();
        }
        Ok(false)
    }

    fn lineage_has_deliberate_stop(&self, _task_id: &str) -> Result<bool, AppError> {
        Ok(false)
    }

    fn list_live_in_lineage(&self, _task_id: &str) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }

    fn list_tasks(&self, _chat_id: &str, _limit: f64) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }

    fn cancel(&self, _task_id: &str, _reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        Ok(false)
    }

    fn resume_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(Some(self.retry(task_id)))
    }

    fn prior_progress_summary(&self, _task_id: &str) -> Result<JsString, AppError> {
        Ok(JsString::new())
    }

    fn on(&self, event: &'static str, listener: SettleListener) -> u64 {
        let id = self.next_listener.get() + 1;
        self.next_listener.set(id);
        self.listeners
            .borrow_mut()
            .push((id, event, Rc::new(listener)));
        id
    }

    fn off(&self, event: &'static str, id: u64) {
        self.listeners
            .borrow_mut()
            .retain(|(at, e, _)| !(*at == id && *e == event));
    }
}

/// One project on disk with its campaign store and the fakes, shared by the managers a test
/// builds on it.
pub(super) struct Rig {
    pub(super) dir: TempDir,
    pub(super) project: String,
    pub(super) db: Db,
    pub(super) storage: Rc<CampaignStorage>,
    pub(super) tasks: Rc<Tasks>,
    pub(super) planner: Rc<Planner>,
    /// What the manager said, as `(chat, text)`.
    pub(super) told: Rc<RefCell<Vec<(String, String)>>>,
    pub(super) health: ProviderHealthRegistry,
}

impl Rig {
    /// The project is `sub` under a new temporary directory (`""`: that directory).
    pub(super) fn new(sub: &str) -> Rig {
        let dir = temp();
        let project = if sub.is_empty() {
            dir.path().to_string()
        } else {
            format!("{}/{sub}", dir.path())
        };
        std::fs::create_dir_all(&project).unwrap();
        let db = Db::spawn().unwrap();
        let store = format!("{}/campaigns.db", dir.path());
        let storage = Rc::new(
            CampaignStorage::new(db.clone(), &store, CampaignStorageOptions::default()).unwrap(),
        );
        Rig {
            dir,
            project,
            db,
            storage,
            tasks: Rc::default(),
            planner: Rc::default(),
            told: Rc::default(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        }
    }

    pub(super) fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.project)
    }

    pub(super) fn said(&self) -> String {
        let told = self.told.borrow();
        told.iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The options of the original's `new CampaignManager({ storage, planner, taskManager,
    /// messenger, projectRoot })`.
    pub(super) fn options(&self) -> CampaignManagerOptions {
        let told = self.told.clone();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, text| {
            told.borrow_mut().push((chat_id, lossy(&text)));
            Box::pin(async { Ok(()) })
        });
        let env = [
            ("TZ".to_owned(), "UTC".to_owned()),
            ("HOME".to_owned(), self.dir.path().to_string()),
        ]
        .into_iter()
        .collect();
        let seed = Rc::new(Cell::new(0.0));
        CampaignManagerOptions {
            storage: self.storage.clone(),
            planner: self.planner.clone(),
            task_manager: self.tasks.clone(),
            messenger,
            project_root: self.project.clone(),
            health: self.health.clone(),
            env,
            db: self.db.clone(),
            random: Rc::new(move || {
                seed.set((seed.get() + 0.137) % 1.0);
                seed.get()
            }),
            implementation_revive_delay_ms: None,
            vision_provider: None,
            verify_compile: None,
            receipts_expected: None,
            build_player: None,
            run_playmode_suite: None,
            delivery_resume_delay_ms: None,
            run_player: None,
            device_installer: None,
            attach: None,
            independent_reviewer: None,
            max_requirement_rows: None,
            max_milestone_attempts: None,
            max_draft_attempts: None,
            approval_timeout_ms: None,
            retry_adoption_grace_ms: None,
            completed_settle_delay_ms: None,
            milestone_time_box_ms: None,
            project_lock_timeout_ms: None,
            style_analysis: None,
            acceptance_author: None,
            run_acceptance_suite: None,
            scope_gate_mode: None,
        }
    }

    pub(super) fn manager(&self) -> Rc<CampaignManager> {
        CampaignManager::new(self.options())
    }

    pub(super) fn get(
        &self,
        id: &str,
    ) -> sb_acceptance::campaign::campaign_storage::StoredCampaign {
        self.storage.get(id).unwrap().unwrap()
    }

    pub(super) fn save(&self, campaign: &Campaign) {
        self.storage.save(&campaign.clone().into()).unwrap();
    }

    /// Changes the stored campaign, as `storage.get` then `storage.save` does.
    pub(super) fn change(&self, id: &str, change: impl FnOnce(&mut Campaign)) {
        let mut stored = self.get(id);
        change(&mut stored);
        self.storage.save(&stored).unwrap();
    }

    /// A campaign object literal of this project, in `state`.
    pub(super) fn campaign(&self, id: &str, state: CampaignState) -> Campaign {
        let now = sb_rt::date_now();
        Campaign {
            id: id.to_owned(),
            chat_id: "chat-1".into(),
            channel_type: "cli".into(),
            user_id: "user-1".into(),
            conversation_id: None,
            project_root: self.project.clone(),
            state,
            idea_text: None,
            started_from: None,
            gdd_path: None,
            gdd_to_confirm: None,
            plan_coverage: None,
            gdd_text: None,
            gdd_sha256: None,
            gdd_revision: None,
            draft_task_id: None,
            draft_attempts: 0.0,
            draft_deferred_since: None,
            milestones: Vec::new(),
            current_milestone: 0.0,
            created_at: now,
            updated_at: now,
            last_error: None,
            auto_revive_at: None,
            stop_requested_at: None,
            stop_generation: None,
            requirements: None,
            requirements_unreadable: None,
            check_faults: None,
            scope_gate_since: None,
            delivery: DeliveryState::default(),
        }
    }
}

/// A milestone as its row of `milestones_json` reads.
pub(super) fn milestone(json: &str) -> sb_acceptance::campaign::model::CampaignMilestone {
    let value: Value = sb_js::json::parse(json).unwrap();
    decode_milestone(&value)
}

/// A campaign as the handlers share it.
pub(super) fn cell(campaign: Campaign) -> CampaignCell {
    CampaignCell::new(campaign.into())
}

/// `expect(text).toMatch(/pattern/flags)`.
pub(super) fn matches(text: &str, pattern: &str, flags: &str) -> bool {
    sb_js::Regex::new(pattern, flags)
        .unwrap()
        .test(text)
        .unwrap()
}
