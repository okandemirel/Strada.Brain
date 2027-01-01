//! The helpers of `src/campaign/campaign-manager.test.ts`: its task manager fake, the fixture
//! its `beforeEach` builds, and the planner its mocks make.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::{Rc, Weak};

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, StoredCampaign};
use sb_acceptance::campaign::model::{
    AttemptEvidence, Campaign, CampaignMilestone, CampaignState, DeliveryState, GateBudgets,
    MilestoneSpec, MilestoneStatus,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;

use crate::campaign::campaign_manager::manager::{
    Attach, BuildPlayer, CampaignManager, CampaignManagerOptions, PlayerFailure, RunPlayer,
    RunPlaymodeSuite, VerifyCompile, VisionProvider,
};
use crate::campaign::campaign_manager::scope_service::CompileVerdict;
use crate::campaign::campaign_manager::tests_support;
pub(super) use crate::campaign::campaign_manager::tests_support::{
    FakePlanner, FakeTasks, FakeVision, HOUR, ctx, extra, gaps, git, js, set_mtime, sleep, write,
};
use crate::campaign::campaign_manager::{CampaignCell, CampaignMessenger};

pub(super) use tests_support::now_ms as now;

pub(super) use tests_support::iso;

pub(super) fn text(value: &JsString) -> String {
    value.to_string_lossy()
}

/// `join(...)`.
pub(super) fn join(parts: &[&str]) -> String {
    sb_js::path::join(parts)
}

pub(super) fn mkdirs(path: &str) {
    std::fs::create_dir_all(path).unwrap();
}

pub(super) fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

pub(super) fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

pub(super) fn remove_tree(path: &str) {
    let found = std::fs::symlink_metadata(path);
    match found {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).unwrap(),
        // A link to a folder is not a file to Windows.
        Ok(_) => sb_log::node_fs::remove_file(path).unwrap(),
        Err(_) => {}
    }
}

pub(super) fn symlink(target: &str, link: &str) {
    sb_log::node_fs::symlink(target, link).unwrap();
}

/// `vi.waitFor`: a state is waited for, up to a minute.
pub(super) async fn wait_for(what: &str, holds: impl FnMut() -> bool) {
    tests_support::wait_until(2.0, what, holds).await;
}

macro_rules! wait {
    ($cond:expr) => {
        $crate::campaign::campaign_manager::tests_camt2::support::wait_for(
            stringify!($cond),
            || $cond,
        )
        .await
    };
}
pub(super) use wait;

/// `git init`, an identity, everything committed; the commit.
pub(super) fn commit_all(root: &str, message: &str) -> String {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@t"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

// ---- the fixture -------------------------------------------------------------------------

type Hook = Rc<dyn Fn()>;

/// The verdict a player run writes: `ok` and the members laid over it.
type NextVerdict = (bool, Vec<(String, Value)>);

/// The variables of the `describe` block.
pub(super) struct Fx {
    pub(super) dir: TempDir,
    /// `projectRoot`.
    pub(super) root: String,
    pub(super) db: Db,
    this: Weak<Fx>,
    storage: RefCell<Rc<CampaignStorage>>,
    tasks: RefCell<Rc<FakeTasks>>,
    /// `chatId, text`.
    pub(super) messages: RefCell<Vec<(String, String)>>,
    pub(super) messenger_down_for: RefCell<Option<String>>,
    pub(super) messenger_hook: RefCell<Option<Hook>>,
    pub(super) compile_verdict: RefCell<CompileVerdict>,
    pub(super) build_targets_asked: RefCell<Vec<Option<String>>>,
    pub(super) build_verdict: RefCell<PlayerBuildEvidence>,
    pub(super) player_runs: RefCell<Vec<String>>,
    pub(super) player_verdict_on_run: RefCell<Option<NextVerdict>>,
    pub(super) after_player_run: RefCell<Option<Hook>>,
    /// `runRecordOnSettle`, a JSON object.
    pub(super) run_record_on_settle: RefCell<Option<String>>,
    /// `manager`.
    manager: RefCell<Option<Rc<CampaignManager>>>,
    /// The planner of the manager the fixture built.
    pub(super) planner: Rc<FakePlanner>,
    live: RefCell<Vec<Rc<CampaignManager>>>,
    random: Cell<u32>,
}

/// Run one case on a fresh fixture, then dispose what it built.
pub(super) fn case<F, Fut>(body: F)
where
    F: FnOnce(Rc<Fx>) -> Fut + 'static,
    Fut: Future<Output = ()>,
{
    sb_rt::run(async move {
        let fx = Fx::new();
        body(fx.clone()).await;
        let live = std::mem::take(&mut *fx.live.borrow_mut());
        for manager in live {
            manager.dispose().unwrap().await;
        }
    })
    .unwrap();
}

impl Fx {
    fn new() -> Rc<Self> {
        let dir = TempDir::new().unwrap();
        let root = join(&[&dir.path(), "project"]);
        mkdirs(&join(&[&root, "docs"]));
        write(
            join(&[&root, "docs", "Game_GDD.md"]),
            "# Test GDD\n\nUnlock table: ...",
        );
        let db = Db::spawn().unwrap();
        let storage = tests_support::open_storage(&db, &join(&[&dir.path(), "campaigns.db"]));
        let planner = FakePlanner::standard();
        let fx = Rc::new_cyclic(|this: &Weak<Fx>| Fx {
            dir,
            root,
            db,
            this: this.clone(),
            storage: RefCell::new(storage),
            tasks: RefCell::new(settling_in(this.clone())),
            messages: RefCell::default(),
            messenger_down_for: RefCell::default(),
            messenger_hook: RefCell::default(),
            compile_verdict: RefCell::new(tests_support::compile(true, true)),
            build_targets_asked: RefCell::default(),
            build_verdict: RefCell::new(tests_support::green_build()),
            player_runs: RefCell::default(),
            player_verdict_on_run: RefCell::new(Some((true, Vec::new()))),
            after_player_run: RefCell::default(),
            run_record_on_settle: RefCell::new(Some(tests_support::GREEN_RECORD.into())),
            manager: RefCell::new(None),
            planner,
            live: RefCell::default(),
            random: Cell::new(7),
        });
        fx.write_playthrough_verdict(true, &[]);
        let mut options = fx.gated_options(fx.planner.clone());
        options.vision_provider = Some(VisionProvider {
            provider: Rc::new(FakeVision::default()),
            name: "vision".into(),
        });
        let attach: Attach = Rc::new(|_, _: Attachment| Box::pin(async { Ok(()) }));
        options.attach = Some(attach);
        options.implementation_revive_delay_ms = Some(10.0);
        let manager = fx.build(options);
        manager.attach_events();
        *fx.manager.borrow_mut() = Some(manager);
        fx
    }

    fn rc(&self) -> Rc<Fx> {
        self.this.upgrade().unwrap()
    }

    pub(super) fn storage(&self) -> Rc<CampaignStorage> {
        self.storage.borrow().clone()
    }

    pub(super) fn tasks(&self) -> Rc<FakeTasks> {
        self.tasks.borrow().clone()
    }

    pub(super) fn manager(&self) -> Rc<CampaignManager> {
        self.manager.borrow().clone().unwrap()
    }

    pub(super) fn set_manager(&self, manager: Rc<CampaignManager>) {
        *self.manager.borrow_mut() = Some(manager);
    }

    pub(super) fn path(&self, parts: &[&str]) -> String {
        let mut all = vec![self.root.as_str()];
        all.extend_from_slice(parts);
        join(&all)
    }

    /// `tasks = new FakeTaskManager(); storage.close(); storage = new CampaignStorage(...)`.
    pub(super) fn fresh(&self, database: &str) {
        *self.tasks.borrow_mut() = settling_in(self.this.clone());
        self.storage().close().unwrap();
        let path = join(&[&self.dir.path(), database]);
        *self.storage.borrow_mut() = tests_support::open_storage(&self.db, &path);
    }

    /// `new CampaignManager({ storage, planner, taskManager, messenger, projectRoot })`; the
    /// messenger records and nothing else.
    pub(super) fn options(&self, planner: Rc<FakePlanner>) -> CampaignManagerOptions {
        self.options_at(planner, &self.root)
    }

    pub(super) fn options_at(
        &self,
        planner: Rc<FakePlanner>,
        root: &str,
    ) -> CampaignManagerOptions {
        let fx = self.rc();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, markdown| {
            let fx = fx.clone();
            Box::pin(async move {
                let said = text(&markdown);
                if fx
                    .messenger_down_for
                    .borrow()
                    .as_ref()
                    .is_some_and(|part| said.contains(part.as_str()))
                {
                    return Err(AppError::new("messenger unavailable"));
                }
                let hook = fx.messenger_hook.borrow().clone();
                if let Some(hook) = hook {
                    hook();
                }
                fx.messages.borrow_mut().push((chat_id, said));
                Ok(())
            })
        });
        let seed = self.random.get();
        self.random.set(seed + 1);
        let state = Cell::new(seed);
        let env = [
            ("TZ".to_owned(), "UTC".to_owned()),
            ("HOME".to_owned(), self.dir.path()),
        ]
        .into_iter()
        .collect();
        CampaignManagerOptions {
            storage: self.storage(),
            planner,
            task_manager: self.tasks(),
            messenger,
            project_root: root.to_owned(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
            env,
            db: self.db.clone(),
            random: Rc::new(move || {
                crate::campaign::campaign_manager::tests_manager::mulberry32(&state)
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

    /// The options with the fixture's compiler, suite, builder and player, and its timings.
    pub(super) fn gated_options(&self, planner: Rc<FakePlanner>) -> CampaignManagerOptions {
        let mut options = self.timed_options(planner);
        options.run_playmode_suite = Some(self.suite_runner());
        options.verify_compile = Some(self.compiler());
        options.build_player = Some(self.builder());
        options.run_player = Some(self.player());
        options
    }

    /// The bare options with `retryAdoptionGraceMs: 10, completedSettleDelayMs: 0` and the
    /// hour's time box.
    pub(super) fn timed_options(&self, planner: Rc<FakePlanner>) -> CampaignManagerOptions {
        let mut options = self.options(planner);
        options.retry_adoption_grace_ms = Some(10.0);
        options.completed_settle_delay_ms = Some(0.0);
        options.milestone_time_box_ms = Some(HOUR);
        options
    }

    pub(super) fn build(&self, options: CampaignManagerOptions) -> Rc<CampaignManager> {
        let manager = CampaignManager::new(options);
        self.live.borrow_mut().push(manager.clone());
        manager
    }

    /// `manager = new CampaignManager(options); manager.attachEvents()`.
    pub(super) fn start(&self, options: CampaignManagerOptions) -> Rc<CampaignManager> {
        let manager = self.build(options);
        manager.attach_events();
        self.set_manager(manager.clone());
        manager
    }

    // ---- the fakes the manager is given --------------------------------------------------

    pub(super) fn suite_runner(&self) -> RunPlaymodeSuite {
        let fx = self.rc();
        Rc::new(move |root, run_id| {
            let fx = fx.clone();
            Box::pin(async move {
                let record = fx.run_record_on_settle.borrow().clone();
                if let Some(record) = record {
                    write_suite_record(&root, &record, Some(&run_id));
                }
                Ok(None)
            })
        })
    }

    pub(super) fn compiler(&self) -> VerifyCompile {
        let fx = self.rc();
        Rc::new(move |_, _| {
            let fx = fx.clone();
            Box::pin(async move { Ok(fx.compile_verdict.borrow().clone()) })
        })
    }

    /// `verifyCompile: async () => ({ ok: true, ran: true, errors: 0 })`.
    pub(super) fn clean_compiler(&self) -> VerifyCompile {
        self.compile_verdict.borrow_mut().errors = Some(0.0);
        self.compiler()
    }

    pub(super) fn builder(&self) -> BuildPlayer {
        let fx = self.rc();
        Rc::new(move |_, target, _| {
            let fx = fx.clone();
            Box::pin(async move {
                fx.build_targets_asked.borrow_mut().push(target);
                Ok(fx.build_verdict.borrow().clone())
            })
        })
    }

    pub(super) fn player(&self) -> RunPlayer {
        let fx = self.rc();
        Rc::new(move |root, artifact, _, _| {
            let fx = fx.clone();
            Box::pin(async move {
                fx.player_runs.borrow_mut().push(text(&artifact));
                let verdict = fx.player_verdict_on_run.borrow().clone();
                if let Some((ok, extra)) = verdict {
                    write_player_verdict(&root, ok, &extra);
                }
                let after = fx.after_player_run.borrow().clone();
                if let Some(after) = after {
                    after();
                }
                Ok::<_, PlayerFailure>(None)
            })
        })
    }

    // ---- what a sprint leaves behind -----------------------------------------------------

    fn on_task_completed(&self) {
        let verdict = self.playthrough_path();
        if exists(&verdict) {
            set_mtime(&verdict, now());
        }
        let record = self.run_record_on_settle.borrow().clone();
        if let Some(record) = record {
            write_suite_record(&self.root, &record, None);
        }
    }

    pub(super) fn playthrough_path(&self) -> String {
        self.path(&["Recordings", "playthrough", "playthrough-verdict.json"])
    }

    /// `writePlaythroughVerdict`.
    pub(super) fn write_playthrough_verdict(&self, ok: bool, extra: &[(&str, Value)]) -> String {
        let over: Vec<(String, Value)> = extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        tests_support::write_playthrough_verdict(&self.root, ok, &over)
    }

    // ---- driving a campaign --------------------------------------------------------------

    pub(super) fn get(&self, id: &str) -> StoredCampaign {
        self.storage().get(id).unwrap().unwrap()
    }

    pub(super) fn save(&self, campaign: &StoredCampaign) {
        self.storage().save(campaign).unwrap();
    }

    pub(super) fn state(&self, id: &str) -> CampaignState {
        self.get(id).state
    }

    /// The milestone's task id, at `at`.
    pub(super) fn task_of(&self, id: &str, at: usize) -> Option<String> {
        self.get(id).milestones[at].evidence.task_id.clone()
    }

    pub(super) fn messages_text(&self, join_with: &str) -> String {
        let messages = self.messages.borrow();
        let all: Vec<&str> = messages.iter().map(|(_, t)| t.as_str()).collect();
        all.join(join_with)
    }

    pub(super) fn last_message(&self) -> String {
        self.messages.borrow().last().unwrap().1.clone()
    }

    pub(super) fn submitted(&self) -> usize {
        self.tasks().submitted()
    }

    /// `manager.startFromGdd(ctx, gdd, path)`: the campaign's id.
    pub(super) fn start_gdd(&self, gdd: &str, path: Option<&str>) -> String {
        self.start_gdd_in("cli-local", gdd, path)
            .with(|c| c.id.clone())
    }

    pub(super) fn start_gdd_in(&self, chat: &str, gdd: &str, path: Option<&str>) -> CampaignCell {
        self.manager()
            .start_from_gdd(&ctx(chat), &js(gdd), path)
            .unwrap()
    }

    /// `settleMilestone(result, explicitTaskId)`.
    pub(super) fn settle(&self, result: &str) {
        let id = format!("task_{}", self.submitted());
        self.settle_task(result, &id);
    }

    pub(super) fn settle_task(&self, result: &str, task_id: &str) {
        self.tasks().set_green_run(
            task_id,
            "All 42 tests passed (unfiltered — the whole PlayMode suite)",
            true,
        );
        self.tasks().emit("task:completed", task_id, result);
    }

    pub(super) fn fail(&self, task_id: &str, reason: &str) {
        self.tasks().emit("task:failed", task_id, reason);
    }

    pub(super) async fn wait_submitted(&self, n: usize) {
        wait_for(&format!("{n} tasks submitted"), || self.submitted() >= n).await;
        assert_eq!(self.submitted(), n);
    }

    /// Start on the fixture's design and walk to the final sprint.
    pub(super) async fn to_final(&self, gdd: &str) -> String {
        let id = self.start_gdd(gdd, Some("docs/Game_GDD.md"));
        self.wait_submitted(1).await;
        self.settle("sprint A done");
        self.wait_submitted(2).await;
        self.settle("sprint B done");
        self.wait_submitted(3).await;
        id
    }

    /// Every sprint reports success until the campaign leaves `executing` or `limit` rounds pass.
    pub(super) async fn rounds(&self, id: &str, limit: usize, say: impl Fn(usize) -> String) {
        for i in 0..limit {
            if self.state(id) != CampaignState::Executing {
                break;
            }
            let before = self.submitted();
            self.settle(&say(i));
            wait!(self.submitted() > before || self.state(id) != CampaignState::Executing);
        }
    }

    pub(super) fn last_error(&self, id: &str) -> String {
        let stored = self.get(id);
        stored.last_error.as_ref().map(text).unwrap_or_default()
    }

    pub(super) async fn wait_state(&self, id: &str, state: CampaignState) {
        wait_for(&format!("state {state:?}"), || self.state(id) == state).await;
    }
}

/// The record a settling sprint leaves: `measuredAt` now unless it says `null`.
fn write_suite_record(root: &str, record: &str, run_id: Option<&str>) {
    let given = tests_support::object_of(record);
    tests_support::write_run_record(root, &given, run_id);
}

pub(super) fn write_player_verdict(root: &str, ok: bool, extra: &[(String, Value)]) {
    tests_support::write_player_verdict(root, ok, extra);
}

/// `new FakeTaskManager()`, whose completed tasks run the fixture's `onTaskCompleted`.
fn settling_in(fx: Weak<Fx>) -> Rc<FakeTasks> {
    let tasks = Rc::new(FakeTasks::default());
    tasks.on_task_completed(move || {
        if let Some(fx) = fx.upgrade() {
            fx.on_task_completed();
        }
    });
    tasks
}

// ---- rows the cases write themselves -----------------------------------------------------

/// A campaign literal of a case: `executing`, on the fixture's project, stamped now.
pub(super) fn campaign(id: &str, chat: &str, root: &str) -> Campaign {
    Campaign {
        id: id.to_owned(),
        chat_id: chat.to_owned(),
        channel_type: "cli".into(),
        user_id: "u".into(),
        conversation_id: None,
        project_root: root.to_owned(),
        state: CampaignState::Executing,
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
        created_at: now(),
        updated_at: now(),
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

pub(super) fn cell(campaign: Campaign) -> CampaignCell {
    CampaignCell::new(campaign.into())
}

pub(super) fn milestone(
    id: &str,
    title: &str,
    prompt: &str,
    status: MilestoneStatus,
    attempts: f64,
) -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec {
            id: id.to_owned(),
            title: js(title),
            prompt: js(prompt),
            ..MilestoneSpec::default()
        },
        status,
        evidence: AttemptEvidence::default(),
        budgets: GateBudgets {
            attempts,
            ..GateBudgets::default()
        },
    }
}

/// A message sharing one document.
pub(super) fn share(name: &str, supplied: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Cli,
        chat_id: "cli-local".into(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "u1".into(),
        text: JsString::new(),
        attachments: Some(vec![Attachment {
            r#type: AttachmentType::Document,
            name: name.to_owned(),
            url: None,
            data: Some(supplied.as_bytes().to_vec()),
            mime_type: None,
            size: None,
        }]),
        reply_to: None,
        reply_token: None,
        timestamp: now(),
    }
}
