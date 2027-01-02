//! What `campaign-manager.test.ts` builds before its cases (lines 1-251 and the `beforeEach` of
//! its first suite): the fake task manager, the fake planner and the outside world of a manager.
//! Shared by the units that port that file.
//!
//! The clock is the real one, as in the original: the settle chains, the git calls and the file
//! times are all real, and a case waits for a state ([`wait_for`]).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, StoredCampaign};
use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_sqlite::Db;

use super::commands::CampaignContext;
use super::manager::{RunAnswer, VisionProvider};
use super::scope_service::CompileVerdict;
use super::tests_support;
pub(super) use super::tests_support::{
    FakePlanner, FakeTasks, FakeVision, gaps, js, json, object_of, planned, set_mtime, write,
};
use super::{CampaignCell, CampaignManager, CampaignManagerOptions, CampaignMessenger};

/// `vi.waitFor`: the state now, or looked at again every 50 ms, then one turn of the runtime.
pub(super) async fn wait_for(what: &str, ok: impl FnMut() -> bool) {
    tests_support::wait_until(50.0, what, ok).await;
    sb_rt::yield_now().await;
}

/// A file the campaign handed to the chat.
#[derive(Clone, Debug)]
pub(super) struct Attached {
    pub(super) chat_id: String,
    pub(super) attachment: Attachment,
}

type Vision = Rc<dyn Fn() -> Result<String, AppError>>;
type DownFor = Rc<dyn Fn(&str) -> bool>;

/// The variables of the `describe`, and the fakes that read them.
pub(super) struct Ctl {
    pub(super) project_root: String,
    /// Chat and text of every message sent.
    pub(super) messages: RefCell<Vec<(String, String)>>,
    /// Matches: the messenger is down for this text.
    pub(super) messenger_down_for: RefCell<Option<DownFor>>,
    /// Runs inside the send, before the message is kept.
    pub(super) messenger_hook: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) compile_verdict: RefCell<CompileVerdict>,
    pub(super) vision_chat: RefCell<Option<Vision>>,
    pub(super) player_runs: RefCell<Vec<String>>,
    /// `ok` and the extra fields of the verdict the built player writes; `None`: it writes none.
    pub(super) player_verdict_on_run: RefCell<Option<(bool, Value)>>,
    pub(super) after_player_run: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) attached: RefCell<Vec<Attached>>,
    pub(super) build_targets_asked: RefCell<Vec<Option<String>>>,
    pub(super) build_verdict: RefCell<PlayerBuildEvidence>,
    /// The NUnit record a settling sprint leaves; `None`: it ran no suite.
    pub(super) run_record: RefCell<Option<Object>>,
}

impl Ctl {
    fn new(project_root: String) -> Self {
        Self {
            project_root,
            messages: RefCell::default(),
            messenger_down_for: RefCell::default(),
            messenger_hook: RefCell::default(),
            compile_verdict: RefCell::new(tests_support::compile(true, true)),
            vision_chat: RefCell::default(),
            player_runs: RefCell::default(),
            player_verdict_on_run: RefCell::new(Some((true, Value::Object(Object::default())))),
            after_player_run: RefCell::default(),
            attached: RefCell::default(),
            build_targets_asked: RefCell::default(),
            build_verdict: RefCell::new(tests_support::green_build()),
            run_record: RefCell::new(Some(object_of(tests_support::GREEN_RECORD))),
        }
    }

    /// Some message holds this text.
    pub(super) fn told(&self, part: &str) -> bool {
        self.messages
            .borrow()
            .iter()
            .any(|(_, text)| text.contains(part))
    }

    /// `messages.at(-1).text`.
    pub(super) fn last_message(&self) -> String {
        self.messages
            .borrow()
            .last()
            .map(|(_, text)| text.clone())
            .unwrap_or_default()
    }

    /// Every message's text, joined by newlines.
    pub(super) fn all_messages(&self) -> String {
        let texts: Vec<String> = self
            .messages
            .borrow()
            .iter()
            .map(|(_, t)| t.clone())
            .collect();
        texts.join("\n")
    }

    /// `writePlaythroughVerdict(ok, extra)`; the path.
    pub(super) fn write_playthrough_verdict(&self, ok: bool, extra: &Value) -> String {
        tests_support::write_playthrough_verdict(&self.project_root, ok, &members(extra))
    }

    /// `writePlayerVerdict(ok, extra, root)`.
    pub(super) fn write_player_verdict(&self, ok: bool, extra: &Value, root: &str) {
        tests_support::write_player_verdict(root, ok, &members(extra));
    }

    /// The NUnit record a settling sprint leaves, unless the case says it ran no suite.
    fn write_run_record(&self, root: &str, run_id: Option<&str>) {
        if let Some(said) = self.run_record.borrow().as_ref() {
            tests_support::write_run_record(root, said, run_id);
        }
    }
}

/// The members of `extra` where it is an object.
fn members(extra: &Value) -> Vec<(String, Value)> {
    let Value::Object(extra) = extra else {
        return Vec::new();
    };
    extra
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect()
}

/// `new FakeTaskManager()`, with the `onTaskCompleted` of `beforeEach`: a sprint that ends has
/// refreshed the play-through verdict and left its NUnit record.
pub(super) fn settling_in(ctl: &Rc<Ctl>) -> Rc<FakeTasks> {
    let tasks = Rc::new(FakeTasks::default());
    let ctl = ctl.clone();
    tasks.on_task_completed(move || {
        let verdict = tests_support::playthrough_path(&ctl.project_root);
        if std::path::Path::new(&verdict).exists() {
            set_mtime(&verdict, sb_rt::date_now());
        }
        ctl.write_run_record(&ctl.project_root, None);
    });
    tasks
}

/// The fixture of `beforeEach`, and the helpers of the `describe`.
pub(super) struct H {
    /// Holds `campaign-mgr-…`.
    pub(super) temp: TempDir,
    pub(super) dir: String,
    pub(super) project_root: String,
    pub(super) db: Db,
    pub(super) storage: Rc<CampaignStorage>,
    pub(super) tasks: Rc<FakeTasks>,
    pub(super) planner: Rc<FakePlanner>,
    pub(super) ctl: Rc<Ctl>,
    pub(super) health: ProviderHealthRegistry,
    pub(super) manager: Rc<CampaignManager>,
    /// `liveManagers`: each is disposed with the fixture.
    live: RefCell<Vec<Rc<CampaignManager>>>,
    /// `repos`: real checkouts a case made.
    pub(super) repos: RefCell<Vec<TempDir>>,
    random: Rc<Cell<u32>>,
}

/// Run one case on a fresh fixture, and take the fixture down as `afterEach` does.
pub(super) fn case<F>(body: F)
where
    F: AsyncFnOnce(&mut H) + 'static,
{
    // A rejection nobody awaits is the case's own business, as under vitest it is a logger's.
    sb_rt::run(async move {
        let mut h = H::new();
        body(&mut h).await;
        h.take_down().await;
    })
    .unwrap();
}

impl H {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();
        let project_root = sb_js::path::join(&[&dir, "project"]);
        write(
            format!("{project_root}/docs/Game_GDD.md"),
            "# Test GDD\n\nUnlock table: ...",
        );
        let ctl = Rc::new(Ctl::new(project_root.clone()));
        ctl.write_playthrough_verdict(true, &Value::Null);
        let db = Db::spawn().unwrap();
        let storage = tests_support::open_storage(&db, &format!("{dir}/campaigns.db"));
        let tasks = settling_in(&ctl);
        let planner = FakePlanner::standard();
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let random = Rc::new(Cell::new(7));
        let parts = Parts {
            dir: &dir,
            project_root: &project_root,
            db: &db,
            storage: &storage,
            tasks: &tasks,
            planner: &planner,
            ctl: &ctl,
            health: &health,
            random: &random,
        };
        let manager = CampaignManager::new(options(&parts));
        manager.attach_events();
        Self {
            live: RefCell::new(vec![manager.clone()]),
            temp,
            dir,
            project_root,
            db,
            storage,
            tasks,
            planner,
            ctl,
            health,
            manager,
            repos: RefCell::default(),
            random,
        }
    }

    /// The options of `beforeEach`, for a case that builds a manager of its own.
    pub(super) fn options(&self) -> CampaignManagerOptions {
        options(&Parts {
            dir: &self.dir,
            project_root: &self.project_root,
            db: &self.db,
            storage: &self.storage,
            tasks: &self.tasks,
            planner: &self.planner,
            ctl: &self.ctl,
            health: &self.health,
            random: &self.random,
        })
    }

    /// `new CampaignManager(...)`: not attached to the events; disposed with the fixture.
    pub(super) fn new_manager(
        &self,
        change: impl FnOnce(&mut CampaignManagerOptions),
    ) -> Rc<CampaignManager> {
        let mut options = self.options();
        change(&mut options);
        let manager = CampaignManager::new(options);
        self.live.borrow_mut().push(manager.clone());
        manager
    }

    /// `storage.close(); storage = new CampaignStorage(join(dir, name))`.
    pub(super) fn fresh_storage(&mut self, name: &str) {
        self.storage.close().unwrap();
        self.storage = tests_support::open_storage(&self.db, &format!("{}/{name}", self.dir));
    }

    async fn take_down(&self) {
        let live = std::mem::take(&mut *self.live.borrow_mut());
        for manager in live {
            manager.dispose().unwrap().await;
        }
        self.storage.close().unwrap();
    }

    pub(super) fn ctx(&self) -> CampaignContext {
        tests_support::ctx("cli-local")
    }

    /// `manager.startFromGdd(ctx, text, "docs/Game_GDD.md")`.
    pub(super) fn start_gdd(&self, text: &str) -> CampaignCell {
        self.manager
            .start_from_gdd(&self.ctx(), &js(text), Some("docs/Game_GDD.md"))
            .unwrap()
    }

    pub(super) fn start_idea(&self, text: &str) -> CampaignCell {
        self.manager
            .start_from_idea(&self.ctx(), &js(text))
            .unwrap()
    }

    pub(super) fn id(&self, campaign: &CampaignCell) -> String {
        campaign.with(|c| c.id.clone())
    }

    /// `storage.get(id)!`.
    pub(super) fn stored(&self, id: &str) -> StoredCampaign {
        self.storage.get(id).unwrap().unwrap()
    }

    pub(super) fn save(&self, campaign: &StoredCampaign) {
        self.storage.save(campaign).unwrap();
    }

    pub(super) async fn submitted(&self, n: usize) {
        wait_for(&format!("{n} submissions"), || self.tasks.submitted() == n).await;
    }

    pub(super) async fn state(&self, id: &str, state: CampaignState) {
        wait_for(&format!("state {}", state.as_str()), || {
            self.stored(id).state == state
        })
        .await;
    }

    pub(super) fn path(&self, relative: &str) -> String {
        sb_js::path::join(&[&self.project_root, relative])
    }

    pub(super) fn write_project(&self, relative: &str, body: &str) {
        write(self.path(relative), body);
    }

    pub(super) fn project_path(&self) -> PathBuf {
        PathBuf::from(&self.project_root)
    }

    /// `settleMilestone(result, explicitTaskId?)`.
    pub(super) fn settle(&self, result: &str) {
        let task_id = format!("task_{}", self.tasks.submitted());
        self.settle_task(result, &task_id);
    }

    pub(super) fn settle_task(&self, result: &str, task_id: &str) {
        self.tasks.set_verification(
            task_id,
            TaskTestVerdict {
                tests_green: Some(true),
                detail: js("All 42 tests passed (unfiltered — the whole PlayMode suite)"),
                unfiltered: Some(true),
                failed_tests: None,
                failed_tests_omitted: None,
                asset_sourcing_blind: None,
                run_integrity: None,
            },
        );
        self.tasks.emit("task:completed", task_id, result);
    }

    /// `failUntilStopped(campaignId, reason)`.
    pub(super) async fn fail_until_stopped(&self, campaign_id: &str, reason: &str) {
        for _ in 0..12 {
            let current = self.stored(campaign_id);
            if (current.state == CampaignState::Failed && current.auto_revive_at.is_none())
                || current.state == CampaignState::Done
            {
                return;
            }
            let submitted = self.tasks.submitted();
            self.tasks
                .emit("task:failed", &format!("task_{submitted}"), reason);
            wait_for("the next attempt or the stop", || {
                let after = self.stored(campaign_id);
                (after.state == CampaignState::Failed && after.auto_revive_at.is_none())
                    || self.tasks.submitted() > submitted
            })
            .await;
        }
        panic!("campaign {campaign_id} never stopped after 12 failed rounds");
    }
}

/// `visionProvider`: answers what the case scripted, or nothing.
fn eye(ctl: &Rc<Ctl>) -> FakeVision {
    let ctl = ctl.clone();
    FakeVision {
        chat: Some(Rc::new(move || {
            let chat = ctl.vision_chat.borrow().clone();
            chat.map_or_else(|| Ok(String::new()), |chat| chat())
        })),
    }
}

struct Parts<'a> {
    dir: &'a str,
    project_root: &'a str,
    db: &'a Db,
    storage: &'a Rc<CampaignStorage>,
    tasks: &'a Rc<FakeTasks>,
    planner: &'a Rc<FakePlanner>,
    ctl: &'a Rc<Ctl>,
    health: &'a ProviderHealthRegistry,
    random: &'a Rc<Cell<u32>>,
}

fn options(parts: &Parts<'_>) -> CampaignManagerOptions {
    let ctl = parts.ctl.clone();
    let messenger: CampaignMessenger = Rc::new(move |chat_id, text| {
        let ctl = ctl.clone();
        Box::pin(async move {
            let text = text.to_string_lossy();
            let down = ctl.messenger_down_for.borrow().clone();
            if down.is_some_and(|down| down(&text)) {
                return Err(AppError::new("messenger unavailable"));
            }
            let hook = ctl.messenger_hook.borrow().clone();
            if let Some(hook) = hook {
                hook();
            }
            ctl.messages.borrow_mut().push((chat_id, text));
            Ok(())
        })
    });
    let state = parts.random.clone();
    let env = [("HOME".to_owned(), parts.dir.to_owned())]
        .into_iter()
        .collect();
    let compile = parts.ctl.clone();
    let build = parts.ctl.clone();
    let suite = parts.ctl.clone();
    let player = parts.ctl.clone();
    let attach = parts.ctl.clone();
    CampaignManagerOptions {
        storage: parts.storage.clone(),
        planner: parts.planner.clone(),
        implementation_revive_delay_ms: Some(10.0),
        vision_provider: Some(VisionProvider {
            provider: Rc::new(eye(parts.ctl)),
            name: "vision".into(),
        }),
        task_manager: parts.tasks.clone(),
        messenger,
        project_root: parts.project_root.to_owned(),
        verify_compile: Some(Rc::new(move |_, _| {
            let verdict = compile.compile_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        })),
        receipts_expected: None,
        build_player: Some(Rc::new(move |_, target, _| {
            build.build_targets_asked.borrow_mut().push(target);
            let verdict = build.build_verdict.borrow().clone();
            Box::pin(async move { Ok(verdict) })
        })),
        run_playmode_suite: Some(Rc::new(move |root, run_id| {
            let ctl = suite.clone();
            Box::pin(async move {
                ctl.write_run_record(&root, Some(&run_id));
                Ok(None::<RunAnswer>)
            })
        })),
        delivery_resume_delay_ms: None,
        run_player: Some(Rc::new(move |root, artifact, _, _| {
            let ctl = player.clone();
            Box::pin(async move {
                ctl.player_runs
                    .borrow_mut()
                    .push(artifact.to_string_lossy());
                let verdict = ctl.player_verdict_on_run.borrow().clone();
                if let Some((ok, extra)) = verdict {
                    ctl.write_player_verdict(ok, &extra, &root);
                }
                let after = ctl.after_player_run.borrow().clone();
                if let Some(after) = after {
                    after();
                }
                Ok(None)
            })
        })),
        device_installer: None,
        attach: Some(Rc::new(move |chat_id, attachment| {
            attach.attached.borrow_mut().push(Attached {
                chat_id,
                attachment,
            });
            Box::pin(async { Ok(()) })
        })),
        independent_reviewer: None,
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
        max_requirement_rows: None,
        health: parts.health.clone(),
        env,
        db: parts.db.clone(),
        random: Rc::new(move || super::tests_manager::mulberry32(&state)),
    }
}
