//! The world of `campaign-manager.test.ts` (lines 1-251 and its `beforeEach`): the fake task
//! manager, the fake planner and the collaborators the tests hand the manager, which is the
//! whole manager with no part stood in for. Times are real ones, as the original's are.
//!
//! What only the other cases of the original's file set (a vision answer, a hook inside a send)
//! has its unset value here.

#![allow(clippy::unwrap_used, clippy::type_complexity)]
#![deny(dead_code)]

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, StoredCampaign};
use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;

use super::commands::CampaignContext;
use super::manager::{
    CampaignManager, CampaignManagerOptions, PlayerFailure, RunAnswer, VisionProvider,
};
use super::scope_service::CompileVerdict;
use super::tests_support;
pub(super) use super::tests_support::{
    FakePlanner, FakeTasks, FakeVision, GREEN_RECORD, compile, iso_now, json, now_ms, planned,
    ready, set_mtime, sleep, write,
};
use super::{CampaignCell, CampaignMessenger};

pub(super) use sb_acceptance::campaign::types::PlayerBuildEvidence;
pub(super) use tests_support::planned as ladder;

/// `LADDER`.
pub(super) fn default_ladder() -> sb_acceptance::campaign::types::PlannedLadder {
    planned(&tests_support::LADDER)
}

// ---------------------------------------------------------------- files

/// `{ ...base, ...over }` written as JSON; both are object texts.
pub(super) fn spread(base: &str, over: &str) -> String {
    let mut out = tests_support::object_of(base);
    for (k, v) in tests_support::extra(over) {
        out.insert(k, v);
    }
    sb_js::json::stringify(&sb_js::json::Value::Object(out)).unwrap()
}

/// `writePlaythroughVerdict(ok, extra)`; `extra` is an object's JSON text. Returns the path.
pub(super) fn write_playthrough_verdict(root: &str, ok: bool, extra: &str) -> String {
    tests_support::write_playthrough_verdict(root, ok, &tests_support::extra(extra))
}

/// `writePlayerVerdict(ok, extra, root)`.
pub(super) fn write_player_verdict(root: &str, ok: bool, extra: &str) {
    tests_support::write_player_verdict(root, ok, &tests_support::extra(extra));
}

/// The NUnit record: `record` is an object's JSON text; `measuredAt` is added unless it names
/// one, and `"measuredAt":null` leaves none.
pub(super) fn write_run_record(root: &str, record: &str, run_id: Option<&str>) {
    tests_support::write_run_record(root, &tests_support::object_of(record), run_id);
}

/// What the harness's `onTaskCompleted` does, and the record a settling sprint leaves.
#[derive(Default)]
pub(super) struct Settling {
    /// `runRecordOnSettle`: an object's JSON text; `None` = the sprint ran no suite.
    pub(super) run_record: RefCell<Option<String>>,
    pub(super) project_root: RefCell<String>,
}

impl Settling {
    fn on_task_completed(&self) {
        let root = self.project_root.borrow().clone();
        let verdict = tests_support::playthrough_path(&root);
        if Path::new(&verdict).exists() {
            set_mtime(&verdict, now_ms());
        }
        if let Some(record) = self.run_record.borrow().as_deref() {
            write_run_record(&root, record, None);
        }
    }
}

fn settling_in(settling: &Rc<Settling>) -> Rc<FakeTasks> {
    let tasks = Rc::new(FakeTasks::default());
    let settling = settling.clone();
    tasks.on_task_completed(move || settling.on_task_completed());
    tasks
}

/// `{ testsGreen, detail, unfiltered }`.
pub(super) fn verdict(
    tests_green: Option<bool>,
    detail: &str,
    unfiltered: Option<bool>,
) -> TaskTestVerdict {
    TaskTestVerdict {
        tests_green,
        detail: detail.into(),
        unfiltered,
        ..TaskTestVerdict::default()
    }
}

// ---------------------------------------------------------------- collaborators

#[derive(Clone, Debug)]
pub(super) struct Told {
    pub(super) chat_id: String,
    pub(super) text: String,
}

/// What the `let`s of the `describe` hold.
pub(super) struct Knobs {
    pub(super) messages: RefCell<Vec<Told>>,
    /// `messengerDownFor`: the send throws when this answers true.
    pub(super) messenger_down_for: RefCell<Option<Rc<dyn Fn(&str) -> bool>>>,
    pub(super) compile_verdict: RefCell<CompileVerdict>,
    pub(super) build_verdict: RefCell<PlayerBuildEvidence>,
}

impl Default for Knobs {
    fn default() -> Self {
        Self {
            messages: RefCell::default(),
            messenger_down_for: RefCell::default(),
            compile_verdict: RefCell::new(compile(true, true)),
            build_verdict: RefCell::new(tests_support::green_build()),
        }
    }
}

// ---------------------------------------------------------------- harness

pub(super) struct Harness {
    pub(super) dir: TempDir,
    pub(super) project_root: String,
    pub(super) db: Db,
    pub(super) knobs: Rc<Knobs>,
    pub(super) settling: Rc<Settling>,
    storage: RefCell<Rc<CampaignStorage>>,
    tasks: RefCell<Rc<FakeTasks>>,
    planner: RefCell<Rc<FakePlanner>>,
    manager: RefCell<Option<Rc<CampaignManager>>>,
    live: RefCell<Vec<Rc<CampaignManager>>>,
    pub(super) health: ProviderHealthRegistry,
}

pub(super) fn ctx() -> CampaignContext {
    tests_support::ctx("cli-local")
}

pub(super) fn message(chat_id: &str, user_id: &str, text: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::from("cli"),
        chat_id: chat_id.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: user_id.to_owned(),
        text: text.into(),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: now_ms(),
    }
}

/// One `it`: the `beforeEach` world, the body, the `afterEach`.
pub(super) fn run_case<F: std::future::Future<Output = ()> + 'static>(
    body: impl FnOnce(Rc<Harness>) -> F + 'static,
) {
    // With no hooks of its own a rejection nobody awaits ends the run, as it fails vitest's.
    sb_rt::run(async move {
        let harness = Harness::new();
        body(harness.clone()).await;
        harness.tear_down().await;
    })
    .unwrap();
}

impl Harness {
    fn new() -> Rc<Self> {
        let dir = TempDir::new().unwrap();
        let project_root = sb_js::path::join(&[&dir.path().to_string(), "project"]);
        write(
            format!("{project_root}/docs/Game_GDD.md"),
            "# Test GDD\n\nUnlock table: ...",
        );
        write_playthrough_verdict(&project_root, true, "{}");
        let db = Db::spawn().unwrap();
        let storage = tests_support::open_storage(&db, &format!("{}/campaigns.db", dir.path()));
        let settling = Rc::new(Settling::default());
        *settling.run_record.borrow_mut() = Some(GREEN_RECORD.to_owned());
        *settling.project_root.borrow_mut() = project_root.clone();
        let tasks = settling_in(&settling);
        let harness = Rc::new(Self {
            dir,
            project_root,
            db,
            knobs: Rc::default(),
            settling,
            storage: RefCell::new(storage),
            tasks: RefCell::new(tasks),
            planner: RefCell::new(FakePlanner::standard()),
            manager: RefCell::default(),
            live: RefCell::default(),
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        });
        let h = harness.clone();
        harness.build(move |o| {
            h.with_suite(o);
            h.with_compile(o);
            h.with_builder(o);
            h.with_player(o);
            h.with_vision(o);
            h.with_attach(o);
            o.implementation_revive_delay_ms = Some(10.0);
        });
        harness.manager().attach_events();
        harness
    }

    async fn tear_down(&self) {
        // The hook runs after the test's own promise jobs: a plan just started is launched by then.
        sleep(0.0).await;
        let live = std::mem::take(&mut *self.live.borrow_mut());
        for manager in live {
            manager.dispose().unwrap().await;
        }
        self.storage().close().unwrap();
    }

    pub(super) fn storage(&self) -> Rc<CampaignStorage> {
        self.storage.borrow().clone()
    }

    pub(super) fn tasks(&self) -> Rc<FakeTasks> {
        self.tasks.borrow().clone()
    }

    pub(super) fn planner(&self) -> Rc<FakePlanner> {
        self.planner.borrow().clone()
    }

    pub(super) fn manager(&self) -> Rc<CampaignManager> {
        self.manager.borrow().clone().unwrap()
    }

    /// `tasks = new FakeTaskManager(); storage.close(); storage = new CampaignStorage(name)`.
    pub(super) fn fresh(&self, db_name: &str) {
        *self.tasks.borrow_mut() = settling_in(&self.settling);
        self.reopen_storage(db_name);
    }

    pub(super) fn reopen_storage(&self, db_name: &str) {
        self.storage().close().unwrap();
        let storage =
            tests_support::open_storage(&self.db, &format!("{}/{db_name}", self.dir.path()));
        *self.storage.borrow_mut() = storage;
    }

    pub(super) fn set_planner(&self, planner: Rc<FakePlanner>) {
        *self.planner.borrow_mut() = planner;
    }

    /// `new CampaignManager({ storage, planner, taskManager, messenger, projectRoot,
    /// retryAdoptionGraceMs: 10, completedSettleDelayMs: 0, milestoneTimeBoxMs: 1h })`, and what
    /// `add` puts beside them. Becomes `manager`; events are not attached.
    pub(super) fn build(
        &self,
        add: impl FnOnce(&mut CampaignManagerOptions),
    ) -> Rc<CampaignManager> {
        let knobs = self.knobs.clone();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, text| {
            let knobs = knobs.clone();
            Box::pin(async move {
                let text = text.to_string_lossy();
                let down = knobs.messenger_down_for.borrow().clone();
                if down.is_some_and(|down| down(&text)) {
                    return Err(AppError::new("messenger unavailable"));
                }
                knobs.messages.borrow_mut().push(Told { chat_id, text });
                Ok(())
            })
        });
        let state = Cell::new(7 + self.live.borrow().len() as u32);
        let env = [
            ("TZ".to_owned(), "UTC".to_owned()),
            ("HOME".to_owned(), self.dir.path().to_string()),
        ]
        .into_iter()
        .collect();
        let mut options = CampaignManagerOptions {
            storage: self.storage(),
            planner: self.planner(),
            task_manager: self.tasks(),
            messenger,
            project_root: self.project_root.clone(),
            health: self.health.clone(),
            env,
            db: self.db.clone(),
            random: Rc::new(move || super::tests_manager::mulberry32(&state)),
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
            retry_adoption_grace_ms: Some(10.0),
            completed_settle_delay_ms: Some(0.0),
            milestone_time_box_ms: Some(60.0 * 60_000.0),
            project_lock_timeout_ms: None,
            style_analysis: None,
            acceptance_author: None,
            run_acceptance_suite: None,
            scope_gate_mode: None,
        };
        add(&mut options);
        let manager = CampaignManager::new(options);
        self.live.borrow_mut().push(manager.clone());
        *self.manager.borrow_mut() = Some(manager.clone());
        manager
    }

    /// `runPlaymodeSuite: suiteRunner`.
    pub(super) fn with_suite(&self, o: &mut CampaignManagerOptions) {
        let settling = self.settling.clone();
        o.run_playmode_suite = Some(Rc::new(move |root, run_id| {
            let settling = settling.clone();
            Box::pin(async move {
                if let Some(record) = settling.run_record.borrow().as_deref() {
                    write_run_record(&root, record, Some(&run_id));
                }
                Ok(None::<RunAnswer>)
            })
        }));
    }

    /// `verifyCompile: async () => compileVerdict`.
    pub(super) fn with_compile(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.verify_compile = Some(Rc::new(move |_, _| {
            let verdict = knobs.compile_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        }));
    }

    /// `buildPlayer`: answers `buildVerdict`.
    pub(super) fn with_builder(&self, o: &mut CampaignManagerOptions) {
        let knobs = self.knobs.clone();
        o.build_player = Some(Rc::new(move |_, _, _| {
            let verdict = knobs.build_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        }));
    }

    /// The fake `runPlayer`: the game is played and won.
    pub(super) fn with_player(&self, o: &mut CampaignManagerOptions) {
        o.run_player = Some(Rc::new(|root, _, _, _| {
            Box::pin(async move {
                write_player_verdict(&root, true, "{}");
                Ok::<_, PlayerFailure>(None)
            })
        }));
    }

    fn with_vision(&self, o: &mut CampaignManagerOptions) {
        o.vision_provider = Some(VisionProvider {
            provider: Rc::new(FakeVision::default()),
            name: "vision".to_owned(),
        });
    }

    fn with_attach(&self, o: &mut CampaignManagerOptions) {
        o.attach = Some(Rc::new(|_, _| Box::pin(async { Ok(()) })));
    }

    pub(super) fn stored(&self, id: &str) -> StoredCampaign {
        self.storage().get(id).unwrap().unwrap()
    }

    /// `storage.save`.
    pub(super) fn save(&self, campaign: &StoredCampaign) {
        self.storage().save(campaign).unwrap();
    }

    /// `manager.startFromGdd(ctx, text, "docs/Game_GDD.md")`.
    pub(super) fn start(&self, gdd: &str) -> CampaignCell {
        self.manager()
            .start_from_gdd(&ctx(), &gdd.into(), Some("docs/Game_GDD.md"))
            .unwrap()
    }

    pub(super) fn submitted(&self) -> usize {
        self.tasks().submitted()
    }

    /// `messages.some((m) => m.text.includes(part))`.
    pub(super) fn told(&self, part: &str) -> bool {
        self.knobs
            .messages
            .borrow()
            .iter()
            .any(|m| m.text.contains(part))
    }

    pub(super) fn texts(&self) -> Vec<String> {
        self.knobs
            .messages
            .borrow()
            .iter()
            .map(|m| m.text.clone())
            .collect()
    }

    pub(super) fn last_text(&self) -> String {
        self.texts().pop().unwrap_or_default()
    }

    /// Waits for the newest message to say `part`: a state is stored before its message is sent.
    #[track_caller]
    pub(super) fn wait_last<'a>(
        &'a self,
        part: &'a str,
    ) -> impl std::future::Future<Output = ()> + 'a {
        self.wait_for(move || self.last_text().contains(part))
    }

    /// `vi.waitFor`: polls every 50 ms until true, for 60 s.
    #[track_caller]
    pub(super) fn wait_for<'a>(
        &self,
        what: impl Fn() -> bool + 'a,
    ) -> impl std::future::Future<Output = ()> + 'a {
        let at = std::panic::Location::caller();
        async move {
            let until = std::time::Instant::now() + Duration::from_secs(60);
            while !what() {
                assert!(std::time::Instant::now() < until, "never reached: {at}");
                sleep(50.0).await;
            }
        }
    }

    /// `await waitFor(() => expect(tasks.submitted).toHaveLength(n))`.
    #[track_caller]
    pub(super) fn wait_submitted(&self, n: usize) -> impl std::future::Future<Output = ()> + '_ {
        self.wait_for(move || self.submitted() == n)
    }

    /// `settleMilestone(result, explicitTaskId?)`.
    pub(super) fn settle(&self, result: &str) {
        let id = format!("task_{}", self.submitted());
        self.settle_task(&id, result);
    }

    pub(super) fn settle_task(&self, task_id: &str, result: &str) {
        self.tasks().set_verification(
            task_id,
            verdict(
                Some(true),
                "All 42 tests passed (unfiltered — the whole PlayMode suite)",
                Some(true),
            ),
        );
        self.tasks().emit("task:completed", task_id, result);
    }

    /// `failUntilStopped(campaignId, reason)`.
    pub(super) async fn fail_until_stopped(&self, campaign_id: &str, reason: &str) {
        for _ in 0..12 {
            let current = self.stored(campaign_id);
            let c = &current.campaign;
            use sb_acceptance::campaign::model::CampaignState as S;
            if (c.state == S::Failed && c.auto_revive_at.unwrap_or(0.0) == 0.0)
                || c.state == S::Done
            {
                return;
            }
            let submitted = self.submitted();
            self.tasks()
                .emit("task:failed", &format!("task_{submitted}"), reason);
            self.wait_for(|| {
                let after = self.stored(campaign_id).campaign;
                let stopped =
                    after.state == S::Failed && after.auto_revive_at.unwrap_or(0.0) == 0.0;
                stopped || self.submitted() > submitted
            })
            .await;
        }
        panic!("campaign {campaign_id} never stopped after 12 failed rounds");
    }
}

/// The repository root as a `PathBuf`, for a file under the project.
pub(super) fn under(root: &str, rel: &str) -> PathBuf {
    Path::new(root).join(rel)
}

/// `symlinkSync(target, link)`, on either system.
pub(super) fn link(target: &str, link: impl AsRef<std::path::Path>) {
    sb_log::node_fs::symlink(target, &link.as_ref().to_string_lossy()).unwrap();
}

/// `realpathSync(path)`.
pub(super) fn real(path: impl AsRef<std::path::Path>) -> String {
    sb_log::node_fs::canonicalize(path.as_ref())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}
