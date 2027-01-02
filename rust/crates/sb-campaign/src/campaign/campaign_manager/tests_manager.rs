//! The recorded scenarios of `CampaignManager` (`fixtures/sb-campaign/W9-CAM2/record-manager.ts`).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_ledger::LedgerReadOptions;
use sb_acceptance::campaign::scope_types::{
    AcceptanceAuthorLike, AcceptanceCompileError, AcceptanceSource, AcceptanceSuiteRunner,
    AcceptanceWriteContext, AcceptanceWriteResult, RequirementRow, SuiteAnswer,
};
use sb_acceptance::campaign::types::{MilestoneLadder, MilestonePlan, PlannedLadder};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::logger::capture::{self, CapturedLine};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};
use sb_sqlite::{Db, Handle};
use sb_tasks::tasks::task_manager::SubmitOptions;
use sb_unity::agents::style::style_analysis::StyleAnalysis;

use super::manager::CampaignCommandGate;
use super::parts::{OtherParts, SettleWork};
use super::planning::CampaignPlanning;
use super::stubs_cam4::LedgerOutcome;
use super::stubs_cam5::{Amended, NamedGdd};
use super::tasks::{CampaignTasks, SettleListener};
use super::{CampaignCell, CampaignManager, CampaignManagerOptions, CampaignMessenger};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};
use crate::re::{Rx, js_regex};

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null))
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).and_then(Value::as_str).cloned()
}

fn plain(value: &Value, key: &str) -> Option<String> {
    text(value, key).map(|t| t.to_string_lossy())
}

fn string(value: &Value) -> String {
    value
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn list(value: &Value, key: &str) -> Vec<JsString> {
    get(value, key)
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

/// What a message with these words in it sets off: some SQL, and a change of a task.
type OnTell = (String, String, Option<(String, Value)>);

/// What the scenario tells the fakes to do, and what they were asked.
#[derive(Default)]
pub(super) struct World {
    pub(super) log: RefCell<Vec<Value>>,
    script: RefCell<Object>,
    /// How often each method was asked since the script was last set.
    calls: RefCell<BTreeMap<String, usize>>,
    pub(super) tasks: RefCell<Vec<Task>>,
    deliberate: RefCell<Vec<String>>,
    next_task: Cell<usize>,
    on_tell: RefCell<Option<OnTell>>,
    manager: RefCell<std::rc::Weak<CampaignManager>>,
    pub(super) listeners: RefCell<Vec<Listening>>,
    next_listener: Cell<u64>,
    /// The option "lineage": a submitted task hangs under the one it names.
    lineage: Cell<bool>,
    project: RefCell<String>,
    /// The commits of the scenario's repository, in order.
    revisions: RefCell<Vec<String>>,
    /// The fingerprints of a project outside git, as they appear.
    trees: RefCell<Vec<String>>,
}

/// One `on`: its id, the event and the listener.
type Listening = (u64, &'static str, Rc<SettleListener>);

impl World {
    fn log<const N: usize>(&self, entry: [Value; N]) {
        self.log.borrow_mut().push(Value::Array(entry.into()));
    }

    fn scripted(&self, key: &str) -> Option<Value> {
        self.script
            .borrow()
            .get(key)
            .filter(|v| !matches!(v, Value::Undefined | Value::Null))
            .cloned()
    }

    fn truthy(&self, key: &str) -> bool {
        self.scripted(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    /// The methods a scenario names in "throws" throw, as a store that cannot be read does.
    fn up(&self, method: &str) -> Result<(), AppError> {
        let throws = self.scripted("throws");
        let throws = throws.as_ref().and_then(Value::as_array);
        let mut calls = self.calls.borrow_mut();
        let call = calls.entry(method.to_owned()).or_insert(0);
        *call += 1;
        let this_call = format!("{method}#{call}");
        let named = |v: &Value| string(v) == method || string(v) == this_call;
        if throws.is_some_and(|all| all.iter().any(named)) {
            return Err(AppError::new(format!("{method} is down")));
        }
        Ok(())
    }

    fn task(&self, id: &str) -> Option<Task> {
        self.tasks.borrow().iter().find(|t| t.id == id).cloned()
    }

    /// A second task of an id takes the place of the first.
    fn keep(&self, task: Task) {
        let mut tasks = self.tasks.borrow_mut();
        match tasks.iter().position(|t| t.id == task.id) {
            Some(at) => tasks[at] = task,
            None => tasks.push(task),
        }
    }

    fn note(&self) -> Option<JsString> {
        self.scripted("ledgerNote")
            .and_then(|v| v.as_str().cloned())
    }

    pub(super) fn new_task(&self, id: &str, chat_id: &str) -> Task {
        Task {
            estimated_cost_usd: None,
            id: id.to_owned(),
            chat_id: chat_id.to_owned(),
            channel_type: String::new(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::Pending,
            prompt: "sprint".into(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: sb_rt::date_now(),
            updated_at: 0.0,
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
        }
    }
}

pub(super) struct Fake(pub(super) Rc<World>);

impl CampaignTasks for Fake {
    fn submit(
        &self,
        chat_id: &str,
        channel_type: &str,
        prompt: &JsString,
        options: SubmitOptions,
    ) -> Result<Task, AppError> {
        self.0.up("submit")?;
        let world = &self.0;
        world.next_task.set(world.next_task.get() + 1);
        let id = format!("t{}", world.next_task.get());
        let mut task = world.new_task(&id, chat_id);
        task.prompt = prompt.clone();
        let mut entry: Vec<Value> = vec![
            "submit".into(),
            id.into(),
            chat_id.into(),
            channel_type.into(),
            prompt.clone().into(),
            or_null(options.campaign_id),
            or_null(options.user_id),
        ];
        if world.lineage.get() {
            task.parent_id = options.parent_id.clone();
            entry.push(or_null(options.parent_id));
            entry.push(or_null(options.conversation_id));
        }
        world.keep(task.clone());
        world.log.borrow_mut().push(Value::Array(entry));
        Ok(task)
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.0.up("getStatus")?;
        Ok(self.0.task(task_id))
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.0.up("findLatestLineageTask")?;
        let Some(mut tip) = self.0.task(task_id) else {
            return Ok(None);
        };
        while let Some(child) = self
            .0
            .tasks
            .borrow()
            .iter()
            .rev()
            .find(|t| t.parent_id.as_deref() == Some(tip.id.as_str()))
        {
            tip = child.clone();
        }
        Ok(Some(tip))
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        self.0.up("findLineageRootId")?;
        let mut task = self.0.task(task_id);
        while let Some(parent) = task
            .as_ref()
            .and_then(|t| t.parent_id.as_deref())
            .and_then(|id| self.0.task(id))
        {
            task = Some(parent);
        }
        Ok(task.map(|t| t.id))
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        self.0.up("isInLineage")?;
        let mut task = self.0.task(task_id);
        while let Some(at) = task.as_ref().filter(|t| t.id != root_id) {
            task = at.parent_id.as_deref().and_then(|id| self.0.task(id));
        }
        Ok(task.is_some())
    }

    fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, AppError> {
        self.0.up("lineageHasDeliberateStop")?;
        Ok(self.0.deliberate.borrow().iter().any(|id| id == task_id))
    }

    fn list_live_in_lineage(&self, task_id: &str) -> Result<Vec<Task>, AppError> {
        self.0.up("listLiveInLineage")?;
        Ok(self
            .0
            .tasks
            .borrow()
            .iter()
            .filter(|t| {
                (t.id == task_id || t.parent_id.as_deref() == Some(task_id))
                    && !matches!(
                        t.status,
                        TaskStatus::Completed | TaskStatus::Cancelled | TaskStatus::Failed
                    )
            })
            .cloned()
            .collect())
    }

    fn list_tasks(&self, chat_id: &str, _limit: f64) -> Result<Vec<Task>, AppError> {
        self.0.up("listTasks")?;
        Ok(self
            .0
            .tasks
            .borrow()
            .iter()
            .rev()
            .filter(|t| t.chat_id == chat_id)
            .cloned()
            .collect())
    }

    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        self.0.up("cancel")?;
        let reason = reason.map(|r| match r {
            TaskCancelReason::User => "user",
            TaskCancelReason::Superseded => "superseded",
        });
        self.0
            .log(["cancel".into(), task_id.into(), or_null(reason)]);
        let mut tasks = self.0.tasks.borrow_mut();
        let task = tasks.iter_mut().find(|t| t.id == task_id);
        Ok(task.map(|t| t.status = TaskStatus::Cancelled).is_some())
    }

    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.0.up("resumeTask")?;
        self.0.log(["resumeTask".into(), task_id.into()]);
        Ok(if self.0.truthy("refuseResume") {
            None
        } else {
            self.0.task(task_id)
        })
    }

    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.0.up("retryTask")?;
        let Some(id) = self.0.scripted("retry") else {
            return Ok(None);
        };
        self.0.log(["retry".into(), task_id.into()]);
        let task = Task {
            parent_id: Some(task_id.to_owned()),
            ..self.0.new_task(&string(&id), "c1")
        };
        self.0.keep(task.clone());
        Ok(Some(task))
    }

    fn prior_progress_summary(&self, _task_id: &str) -> Result<JsString, AppError> {
        self.0.up("priorProgressSummary")?;
        let said = self.0.scripted("progress");
        Ok(said.and_then(|v| v.as_str().cloned()).unwrap_or_default())
    }

    fn on(&self, event: &'static str, listener: SettleListener) -> u64 {
        let world = &self.0;
        world.log(["on".into(), event.into()]);
        let id = world.next_listener.get() + 1;
        world.next_listener.set(id);
        let listening = (id, event, Rc::new(listener));
        world.listeners.borrow_mut().push(listening);
        id
    }

    fn off(&self, event: &'static str, id: u64) {
        self.0.log(["off".into(), event.into()]);
        let mut listeners = self.0.listeners.borrow_mut();
        listeners.retain(|(at, e, _)| !(*at == id && *e == event));
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Fake {
    async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        gdd_path: Option<&JsString>,
        style_note: Option<&JsString>,
        scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        self.0.log([
            "plan".into(),
            gdd_text.clone().into(),
            or_null(gdd_path.cloned()),
            or_null(style_note.cloned()),
            or_null(scope_gate.map(|m| m.as_str())),
        ]);
        if let Some(message) = self.0.scripted("planError") {
            return Err(Error::new(string(&message)));
        }
        let ladder = self.0.scripted("ladder").unwrap();
        let milestones = get(&ladder, "milestones")
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .map(|m| MilestonePlan {
                title: text(m, "title").unwrap(),
                prompt: text(m, "prompt").unwrap(),
                covered_sections: list(m, "coveredSections"),
                deliverables: list(m, "deliverables"),
            })
            .collect();
        let num = |key: &str| get(&ladder, key).and_then(Value::as_number).unwrap();
        Ok(PlannedLadder {
            ladder: MilestoneLadder {
                milestones,
                excluded: list(&ladder, "excluded"),
            },
            uncovered_sections: list(&ladder, "uncoveredSections"),
            total_sections: num("totalSections"),
            min_milestones: num("minMilestones"),
            max_milestones: num("maxMilestones"),
        })
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        Ok(JsString::new())
    }

    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        milestones: &[CoverageMilestone],
        options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        held_out::resolve(&self.0, gdd_text, requirements, milestones, options)
    }

    async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        held_out::audit(&self.0, gdd_text, milestones, options)
    }
}

#[async_trait::async_trait(?Send)]
impl OtherParts for Fake {
    fn submit_current_milestone(
        &self,
        campaign: &CampaignCell,
        count_attempt: Option<bool>,
    ) -> Result<(), Error> {
        let (id, at, chat_id, channel) = campaign.with(|c| {
            (
                c.id.clone(),
                c.current_milestone,
                c.chat_id.clone(),
                c.channel_type.clone(),
            )
        });
        self.0.log([
            "part".into(),
            "submit".into(),
            id.clone().into(),
            at.into(),
            or_null(count_attempt),
        ]);
        campaign.with(|c| c.state = CampaignState::Executing);
        let runs = self
            .0
            .scripted("submitRuns")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let at = at as usize;
        if runs && campaign.with(|c| c.milestones.len() > at) {
            let options = SubmitOptions {
                campaign_id: Some(id),
                ..SubmitOptions::default()
            };
            let task = self.submit(&chat_id, &channel, &"sprint".into(), options)?;
            campaign.with(|c| {
                c.freeze_milestone_order();
                let m = &mut c.milestones[at];
                m.status = MilestoneStatus::Running;
                let now = sb_rt::date_now();
                m.evidence.started_at_ms.get_or_insert(now);
                m.evidence.attempt_started_at_ms = Some(now);
                m.evidence.task_id = Some(task.id.clone());
                m.evidence.task_ids.get_or_insert_default().push(task.id);
                let assigned = ["startedAtMs", "attemptStartedAtMs", "taskId", "taskIds"];
                c.order_milestone_keys(at, &assigned);
            });
        }
        let manager = self.0.manager.borrow().upgrade().unwrap();
        manager.persist(campaign, false)?;
        Ok(())
    }

    fn enqueue_settle(&self, _campaign_id: &str, work: SettleWork) {
        sb_rt::detach("work", async move {
            work().await.map_err(|e| sb_rt::Thrown(e.message))
        });
    }

    async fn handle_task_settled(
        &self,
        task_id: &str,
        status: TaskStatus,
        output: &JsString,
    ) -> Result<(), Error> {
        self.0.log([
            "part".into(),
            "settled".into(),
            task_id.into(),
            status.as_str().into(),
            output.clone().into(),
        ]);
        Ok(())
    }

    async fn on_draft_settled(
        &self,
        campaign: &CampaignCell,
        status: TaskStatus,
        output: &JsString,
    ) -> Result<(), Error> {
        let id = campaign.with(|c| c.id.clone());
        self.0.log([
            "part".into(),
            "draftSettled".into(),
            id.into(),
            status.as_str().into(),
            output.clone().into(),
        ]);
        Ok(())
    }

    async fn on_milestone_outcome(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: &JsString,
        count_attempt: bool,
    ) -> Result<(), Error> {
        let id = campaign.with(|c| c.id.clone());
        self.0.log([
            "part".into(),
            "outcome".into(),
            id.into(),
            milestone_id.into(),
            status.as_str().into(),
            output.clone().into(),
            count_attempt.into(),
        ]);
        Ok(())
    }

    async fn project_revision(&self) -> Result<String, Error> {
        Ok("abc123".to_owned())
    }

    async fn ensure_ledger(&self, campaign: &CampaignCell) -> Result<LedgerOutcome, Error> {
        let id = campaign.with(|c| c.id.clone());
        self.0
            .log(["part".into(), "ensureLedger".into(), id.into()]);
        Ok(LedgerOutcome {
            changed: self.0.truthy("ledgerChanged"),
            note: self.0.note(),
        })
    }

    fn ensure_ledger_read(&self, campaign: &CampaignCell) -> Result<LedgerOutcome, Error> {
        let id = campaign.with(|c| c.id.clone());
        self.0
            .log(["part".into(), "ensureLedgerRead".into(), id.into()]);
        Ok(LedgerOutcome {
            changed: self.0.truthy("ledgerChanged"),
            note: self.0.note(),
        })
    }

    async fn complete_ledger_pass_after_submit(&self, campaign_id: &str) -> Result<(), Error> {
        self.0
            .log(["part".into(), "completeLedger".into(), campaign_id.into()]);
        Ok(())
    }

    fn ledger_options(&self, _campaign: &CampaignCell) -> Result<LedgerReadOptions, Error> {
        Ok(LedgerReadOptions::default())
    }

    fn amend_approved_gdd(&self, campaign_id: &str) -> Result<Option<Amended>, Error> {
        self.0
            .log(["part".into(), "amend".into(), campaign_id.into()]);
        Ok(self.0.scripted("amend").map(|a| Amended {
            hash: plain(&a, "hash").unwrap(),
            note: text(&a, "note"),
        }))
    }

    async fn gather_independent_review(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let id = campaign.with(|c| c.id.clone());
        self.0.log(["part".into(), "review".into(), id.into()]);
        Ok(())
    }

    async fn build_delivery_report(
        &self,
        campaign: &CampaignCell,
        _negative_controls: bool,
    ) -> Result<JsString, Error> {
        let id = campaign.with(|c| c.id.clone());
        self.0.log(["part".into(), "report".into(), id.into()]);
        Ok("REPORT".into())
    }

    fn find_newest_gdd_path(&self, _written_since: Option<f64>) -> Result<Option<String>, Error> {
        self.0.log(["part".into(), "findNewest".into()]);
        Ok(self.0.scripted("newest").map(|v| string(&v)))
    }

    fn read_named_gdd(&self, named: &str) -> Result<NamedGdd, Error> {
        self.0
            .log(["part".into(), "readNamed".into(), named.into()]);
        let found = self.0.scripted("named").and_then(|n| n.get(named).cloned());
        Ok(match found {
            Some(found) => NamedGdd::Read {
                text: text(&found, "text").unwrap(),
                path: plain(&found, "path").unwrap(),
                source: plain(&found, "source").unwrap(),
            },
            None => NamedGdd::Refusal(format!("cannot read {named}").into()),
        })
    }

    fn persist_supplied_gdd(
        &self,
        gdd_text: &JsString,
        source_name: &JsString,
        held: Option<bool>,
    ) -> Result<Option<String>, Error> {
        self.0.log([
            "part".into(),
            "persistSupplied".into(),
            gdd_text.clone().into(),
            source_name.clone().into(),
            or_null(held),
        ]);
        let persisted = self.0.script.borrow().get("persisted").cloned();
        Ok(match persisted {
            None => Some("docs/GDD.md".to_owned()),
            Some(v) => v.as_str().map(JsString::to_string_lossy),
        })
    }

    fn record_campaign_history(&self, _campaign: &CampaignCell) -> Result<(), Error> {
        Ok(())
    }
}

/// A second connection, as the recorder's.
#[derive(Clone)]
struct Side {
    db: Db,
    handle: Handle,
    base: f64,
}

impl Side {
    fn exec(&self, sql: &str) {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }

    fn rows(&self) -> Vec<Value> {
        self.db
            .with(&self.handle, |c| {
                sb_sqlite::all(c, "SELECT * FROM campaigns ORDER BY rowid", &[])
            })
            .unwrap()
            .into_iter()
            .map(Value::Object)
            .collect()
    }

    /// The stored delivery packages; none before the table is made with the first one.
    fn packages(&self) -> Vec<Value> {
        self.db
            .with(&self.handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT campaign_id, revision, task_id, campaign_state, document_json FROM delivery_packages ORDER BY rowid",
                    &[],
                )
            })
            .unwrap_or_default()
            .into_iter()
            .map(Value::Object)
            .collect()
    }

    fn fill(&self, sql: &str) -> String {
        let mut out = sql.to_owned();
        for (i, row) in self.rows().iter().enumerate() {
            let id = get(row, "id").map(string).unwrap_or_default();
            out = out.replace(&format!("{{id{}}}", i + 1), &id);
        }
        // A time, as an offset from the start.
        while let Some((before, rest)) = out.split_once("{@") {
            let (offset, after) = rest.split_once('}').unwrap();
            let at = self.base + offset.parse::<f64>().unwrap();
            out = format!("{before}{at}{after}");
        }
        out
    }
}

struct Run {
    world: Rc<World>,
    root: TempDir,
    db: Db,
    side: Side,
    options: Value,
    /// One for the whole process, so it outlives a restart.
    health: ProviderHealthRegistry,
    /// One sequence for the whole scenario, as the recorder has one.
    random: Rc<Cell<u32>>,
    whole: bool,
}

impl Run {
    fn project(&self) -> String {
        format!("{}/project", self.root.path())
    }

    fn manager(&self) -> Rc<CampaignManager> {
        self.manager_with(|_| {})
    }

    fn manager_with(
        &self,
        change: impl FnOnce(&mut CampaignManagerOptions),
    ) -> Rc<CampaignManager> {
        let db_path = format!("{}/campaigns.db", self.root.path());
        let storage =
            CampaignStorage::new(self.db.clone(), &db_path, CampaignStorageOptions::default())
                .unwrap();
        let world = self.world.clone();
        let side = self.side.clone();
        let messenger: CampaignMessenger = Rc::new(move |chat_id, markdown| {
            let (world, side) = (world.clone(), side.clone());
            Box::pin(async move {
                world.log(["tell".into(), chat_id.into(), markdown.clone().into()]);
                let hit = world
                    .on_tell
                    .borrow()
                    .as_ref()
                    .is_some_and(|(part, ..)| markdown.to_string_lossy().contains(part));
                if hit && let Some((_, sql, task)) = world.on_tell.borrow_mut().take() {
                    side.exec(&sql);
                    if let Some((id, patch)) = task {
                        change_task(&world, &id, &patch);
                    }
                }
                if world.truthy("tellFails") {
                    return Err(AppError::new("channel down"));
                }
                Ok(())
            })
        });
        let state = self.random.clone();
        let env = [("TZ".to_owned(), "UTC".to_owned())].into_iter().collect();
        let number = |key: &str| get(&self.options, key).and_then(Value::as_number);
        let author: Option<Rc<dyn AcceptanceAuthorLike>> =
            plain(&self.options, "author").map(|name| Rc::new(Author(name)) as _);
        let suite: AcceptanceSuiteRunner =
            Rc::new(|_, _, _| Box::pin(async { Ok(SuiteAnswer::default()) }));
        let style = StyleAnalysis::new(None, None);
        let mut options = CampaignManagerOptions {
            storage: Rc::new(storage),
            planner: Rc::new(Fake(self.world.clone())),
            task_manager: Rc::new(Fake(self.world.clone())),
            messenger,
            project_root: self.project(),
            approval_timeout_ms: number("approvalTimeoutMs"),
            health: self.health.clone(),
            env,
            db: self.db.clone(),
            random: Rc::new(move || mulberry32(&state)),
            implementation_revive_delay_ms: number("implementationReviveDelayMs"),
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
            max_requirement_rows: number("maxRequirementRows"),
            max_milestone_attempts: number("maxMilestoneAttempts"),
            max_draft_attempts: number("maxDraftAttempts"),
            retry_adoption_grace_ms: None,
            completed_settle_delay_ms: None,
            milestone_time_box_ms: number("milestoneTimeBoxMs"),
            project_lock_timeout_ms: None,
            style_analysis: get(&self.options, "style").map(|_| Rc::new(style)),
            acceptance_author: author,
            run_acceptance_suite: get(&self.options, "suite").map(|_| suite),
            scope_gate_mode: plain(&self.options, "scopeGateMode").and_then(|mode| {
                [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On]
                    .into_iter()
                    .find(|m| m.as_str() == mode)
            }),
        };
        if self.whole {
            settle::fakes(&mut options, &self.world, &self.options);
            held_out::fakes(&mut options, &self.world, &self.options, &self.side);
        }
        change(&mut options);
        let manager = CampaignManager::new(options);
        if !self.whole {
            manager.set_other_parts(Rc::new(Fake(self.world.clone())));
        }
        let world = self.world.clone();
        *manager.project_history.borrow_mut() = Some(Rc::new(move |input| {
            world.log([
                "history".into(),
                input.kind.as_str().into(),
                input.summary.clone().into(),
                or_null(input.owner.as_ref().and_then(|o| o.user_id.clone())),
                or_null(input.version.as_ref().map(|v| {
                    let parts = [
                        ("campaignRevision", &v.campaign_revision),
                        ("commitSha", &v.commit_sha),
                    ];
                    let parts = parts.into_iter();
                    Value::Object(
                        parts
                            .filter_map(|(k, v)| Some((k.to_owned(), Value::from(v.clone()?))))
                            .collect(),
                    )
                })),
                or_null(input.payload.clone().map(Value::Object)),
                or_null(input.dedupe_key.clone()),
            ]);
            if world.truthy("historyFails") {
                return Err(AppError::new("history is down"));
            }
            Ok(None)
        }));
        *self.world.manager.borrow_mut() = Rc::downgrade(&manager);
        manager
    }
}

/// A writer that is configured and never asked.
struct Author(String);

#[async_trait::async_trait(?Send)]
impl AcceptanceAuthorLike for Author {
    async fn write(
        &self,
        _rows: &[RequirementRow],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        Err(AppError::new("not scripted"))
    }

    async fn regenerate(
        &self,
        _row: &RequirementRow,
        _problems: &[JsString],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        Err(AppError::new("not scripted"))
    }

    async fn repair_compile(
        &self,
        _file: &AcceptanceSource,
        _errors: &[AcceptanceCompileError],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        Err(AppError::new("not scripted"))
    }

    async fn rebind(
        &self,
        _row: &RequirementRow,
        _body: &JsString,
        _surface: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        Err(AppError::new("not scripted"))
    }

    async fn revise(
        &self,
        _row: &RequirementRow,
        _body: &JsString,
        _reason: &JsString,
        _failure_message: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        Err(AppError::new("not scripted"))
    }

    fn describe(&self) -> String {
        self.0.clone()
    }
}

/// Times as offsets from the start, and what only a clock face shows left out.
fn masked(value: &Value, base: f64, root: &str) -> Value {
    let near = |n: f64| (n - base).abs() < 1e10;
    match value {
        Value::Number(n) if near(*n) => {
            format!("@{}", sb_js::number::number_to_string(n - base)).into()
        }
        Value::String(s) => mask_text(&s.to_string_lossy().replace(root, "<root>"), base).into(),
        Value::Array(all) => Value::Array(all.iter().map(|v| masked(v, base, root)).collect()),
        Value::Object(all) => Value::Object(
            all.iter()
                .map(|(k, v)| {
                    let key = k.to_string_lossy();
                    let v = if key == "documentSha256" {
                        "<sha>".into()
                    } else {
                        masked(v, base, root)
                    };
                    (key, v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

js_regex!(CLOCK, r"\d{1,2}:\d{2}:\d{2}(\s?[AP]M)?", "g");
js_regex!(ISO, r"\d{4}-\d\d-\d\dT[\d:.]+Z", "g");
js_regex!(DELIVERY, r"(:delivery:\d+:)[0-9a-f]{64}", "g");
js_regex!(DAY, r", \d{4}-\d\d-\d\d\)", "g");

fn mask_text(text: &str, base: f64) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let units = DELIVERY.sub(&units, "$1<sha>").unwrap();
    let units = CLOCK.sub(&units, "<clock>").unwrap();
    let units = ISO.sub(&units, "<iso>").unwrap();
    let out = String::from_utf16_lossy(&DAY.sub(&units, ", <day>)").unwrap());
    // Thirteen-digit times near the start.
    let chars: Vec<char> = out.chars().collect();
    let mut result = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let digits: String = chars[i..j].iter().collect();
            match digits.parse::<f64>() {
                Ok(n) if sb_js::len16(&digits) == 13 && (n - base).abs() < 1e10 => {
                    result.push_str(&format!("@{}", sb_js::number::number_to_string(n - base)));
                }
                _ => result.push_str(&digits),
            }
            i = j;
        } else {
            result.push(chars[i]);
            i += 1;
        }
    }
    result
}

/// The recorder's `random`.
pub(super) fn mulberry32(state: &Cell<u32>) -> f64 {
    state.set(state.get().wrapping_add(0x6d2b_79f5));
    let s = state.get();
    let mut t = (s ^ (s >> 15)).wrapping_mul(s | 1);
    t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
    f64::from(t ^ (t >> 14)) / 4_294_967_296.0
}

/// A file of the project, stamped with the scenario's clock.
fn write_at(path: &std::path::Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let iso = sb_js::date::to_iso_string(sb_rt::date_now()).unwrap();
    std::fs::write(path, body.replace("{now}", &iso)).unwrap();
    stamp(path);
}

fn stamp(path: &std::path::Path) {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(sb_rt::date_now() as u64);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

fn decode_base64(text: &str) -> Vec<u8> {
    let (mut out, mut bits, mut held) = (Vec::new(), 0_u32, 0_u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        bits = (bits << 6) | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

/// `whole`: no part of the manager is stood in for (the W9-CAM3 recording).
async fn play(scenario: Value, whole: bool) -> Value {
    sb_rt::use_virtual_time();
    // The recorder starts on a whole second, and a commit's time is one.
    sb_rt::sleep(1000.0 - sb_rt::date_now() % 1000.0).await;
    let base = sb_rt::date_now();
    let root = TempDir::new().unwrap();
    std::fs::create_dir_all(std::path::Path::new(&root.path()).join("project")).unwrap();
    let db = Db::spawn().unwrap();
    let db_path = format!("{}/campaigns.db", root.path());
    drop(CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap());
    let handle = db.open(&db_path).unwrap();
    let run = Run {
        world: Rc::default(),
        health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        random: Rc::new(Cell::new(7)),
        side: Side {
            db: db.clone(),
            handle,
            base,
        },
        db,
        root,
        whole,
        options: get(&scenario, "options").cloned().unwrap_or(Value::Null),
    };
    let world = run.world.clone();
    world.lineage.set(get(&run.options, "lineage").is_some());
    *world.project.borrow_mut() = run.project();
    let mut manager = run.manager();
    let mut held: Option<CampaignCell> = None;
    let stored = |manager: &CampaignManager, id: &str| -> CampaignCell {
        CampaignCell::new(manager.storage.get(id).unwrap().unwrap())
    };
    let mut steps = Vec::new();
    let logs = std::env::var_os(LOG_RUN).is_some();
    for step in get(&scenario, "steps").and_then(Value::as_array).unwrap() {
        world.log.borrow_mut().clear();
        if logs {
            capture::start();
        }
        let step = step.as_array().unwrap();
        let arg = |i: usize| step.get(i).cloned().unwrap_or(Value::Null);
        let word = |i: usize| string(&arg(i));
        let maybe = |i: usize| arg(i).as_str().map(JsString::to_string_lossy);
        let result: Result<Value, Error> = match word(0).as_str() {
            "msg" => {
                let attachments = arg(4).as_array().map(|all| {
                    all.iter()
                        .map(|a| Attachment {
                            r#type: AttachmentType::Document,
                            name: plain(a, "name").unwrap().into(),
                            url: None,
                            data: Some(decode_base64(&plain(a, "b64").unwrap())),
                            mime_type: None,
                            size: None,
                        })
                        .collect()
                });
                let message = IncomingMessage {
                    attachments,
                    ..message(word(1), word(2), word(3).into())
                };
                manager.try_handle_incoming(&message).await.map(Value::from)
            }
            "file" => {
                let path = std::path::Path::new(&run.root.path())
                    .join("project")
                    .join(word(1));
                write_at(&path, &word(2));
                Ok(Value::Null)
            }
            "file64" => {
                let path = std::path::Path::new(&run.project()).join(word(1));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, decode_base64(&word(2))).unwrap();
                stamp(&path);
                Ok(Value::Null)
            }
            "remove" => {
                let _ = std::fs::remove_file(
                    std::path::Path::new(&run.root.path())
                        .join("project")
                        .join(word(1)),
                );
                Ok(Value::Null)
            }
            "git" => {
                let args: Vec<String> = step[1..].iter().map(string).collect();
                held_out::git(&world, &run.project(), &args);
                Ok(Value::Null)
            }
            "set" => {
                world.script.borrow_mut().insert(word(1), arg(2));
                world.calls.borrow_mut().clear();
                Ok(Value::Null)
            }
            "quota" => {
                manager
                    .health
                    .record_quota_exhausted(&word(1), "429 quota exhausted");
                Ok(Value::Null)
            }
            "sql" => {
                run.side.exec(&run.side.fill(&word(1)));
                Ok(Value::Null)
            }
            "onTell" => {
                *world.on_tell.borrow_mut() = Some((
                    word(1),
                    run.side.fill(&word(2)),
                    step.get(4).map(|patch| (word(3), patch.clone())),
                ));
                Ok(Value::Null)
            }
            "task" => {
                if whole {
                    change_task(&world, &word(1), &arg(2));
                } else {
                    set_task(&world, &word(1), &arg(2));
                }
                Ok(Value::Null)
            }
            "advance" => {
                sb_rt::sleep(arg(1).as_number().unwrap().min(2_147_483_647.0)).await;
                let rest = arg(1).as_number().unwrap() - 2_147_483_647.0;
                if rest > 0.0 {
                    sb_rt::sleep(rest).await;
                }
                Ok(Value::Null)
            }
            "restart" => {
                manager.dispose().unwrap().await;
                manager = run.manager();
                manager.resume_active().await.map(|()| Value::Null)
            }
            "cancelCmd" => manager
                .cancel_by_command(&word(1), maybe(2).as_deref())
                .await
                .map(Value::from),
            "reviveCmd" => manager
                .revive_by_command(&word(1), maybe(2).as_deref())
                .await
                .map(Value::from),
            "waive" => manager
                .waive_by_command(&word(1), &word(2), &word(3).into(), &word(4).into())
                .await
                .map(Value::from),
            "rows" => manager
                .describe_rows(maybe(1).as_deref(), maybe(2).map(JsString::from).as_ref())
                .map(or_null),
            "rejudge" => manager
                .rejudge_by_command(
                    maybe(1).as_deref(),
                    maybe(2).map(|id| run.side.fill(&id)).as_deref(),
                )
                .map(or_null),
            "status" => manager.describe_status(maybe(1).as_deref()).map(|s| {
                or_null(s.map(|s| {
                    Value::Array(vec![
                        s.id.into(),
                        s.state.as_str().into(),
                        (s.milestones.len() as f64).into(),
                    ])
                }))
            }),
            "attach" => {
                manager.attach_events();
                Ok(Value::Null)
            }
            "emit" => {
                let hearing: Vec<_> = world
                    .listeners
                    .borrow()
                    .iter()
                    .filter(|(_, event, _)| *event == word(1))
                    .map(|(_, _, listener)| listener.clone())
                    .collect();
                for listener in hearing {
                    listener(&word(2), &word(3).into()).unwrap();
                }
                Ok(Value::Null)
            }
            "wiring" => {
                let wiring = manager.scope_gate_wiring();
                Ok(object([
                    ("mode", wiring.mode.as_str().into()),
                    ("writer", or_null(wiring.writer)),
                    ("runner", wiring.runner.into()),
                ]))
            }
            "gate" => {
                let answer = Some(arg(1)).filter(|a| !matches!(a, Value::Null));
                manager.set_command_gate(answer.map(|a| command_gate(world.clone(), a)));
                Ok(Value::Null)
            }
            "follow" => {
                manager.follow_requester(&IncomingMessage {
                    conversation_id: maybe(3),
                    ..message(word(1), word(2), "hi".into())
                });
                Ok(Value::Null)
            }
            "answer" => manager
                .try_handle_approval(&word(1), &word(2).into(), None)
                .await
                .map(Value::from),
            "link" => {
                let path = std::path::Path::new(&run.project()).join(word(1));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let target = word(2).replace("<root>", &run.root.path());
                std::os::unix::fs::symlink(target, path).unwrap();
                Ok(Value::Null)
            }
            "selfRevive" => {
                let campaign = stored(&manager, &run.side.fill(&word(1)));
                let current = campaign.with(|c| {
                    let at = c.current_milestone as usize;
                    c.milestones[at].spec.id.clone()
                });
                manager
                    .self_revive_implementation(&campaign, &current, &word(2), &word(3).into())
                    .await
                    .map(Value::from)
            }
            "resubmitSoon" => {
                manager.resubmit_soon(&run.side.fill(&word(1)));
                Ok(Value::Null)
            }
            "current" => manager
                .generation_is_current(&stored(&manager, &run.side.fill(&word(1))))
                .map(Value::from),
            "cause" => Ok(manager.outage_cause(&word(1).into()).into()),
            "hold" => {
                held = Some(stored(&manager, &run.side.fill(&word(1))));
                Ok(Value::Null)
            }
            "save" => save_held(&manager, held.as_ref().unwrap(), &arg(1)),
            "dispose" => {
                manager.dispose().unwrap().await;
                Ok(Value::Null)
            }
            other => panic!("unknown step {other}"),
        };
        let result = result.unwrap_or_else(|e| object([("thrown", e.message().into())]));
        if whole {
            sb_rt::sleep(2.0).await;
        } else {
            sb_rt::idle().await;
        }
        let now = object([
            ("result", result),
            ("log", Value::Array(world.log.borrow().clone())),
            ("rows", Value::Array(run.side.rows())),
        ]);
        let mut now = now;
        if whole && let Value::Object(now) = &mut now {
            now.insert("packages", Value::Array(run.side.packages()));
        }
        if logs && let Value::Object(now) = &mut now {
            now.insert("logs", captured(capture::take()));
        }
        let now = held_out::revisions_masked(&world, now);
        steps.push(masked(&now, base, &run.root.path().to_string()));
    }
    Value::Array(steps)
}

fn message(chat_id: String, user_id: String, text: JsString) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::from("telegram"),
        chat_id,
        conversation_id: None,
        monitor_scope: None,
        user_id,
        text,
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: sb_rt::date_now(),
    }
}

fn command_gate(world: Rc<World>, answer: Value) -> CampaignCommandGate {
    Rc::new(move |caller, command, args| {
        let args = args.into_iter().map(Value::from).collect();
        world.log([
            "gate".into(),
            caller.chat_id.into(),
            or_null(caller.user_id),
            or_null(caller.channel_type),
            command.as_str().into(),
            Value::Array(args),
        ]);
        let answer = answer.as_bool();
        Box::pin(async move { answer.ok_or_else(|| AppError::new("the gate is down")) })
    })
}

/// The copy "hold" took, written after whatever was stored since.
fn save_held(
    manager: &CampaignManager,
    held: &CampaignCell,
    change: &Value,
) -> Result<Value, Error> {
    held.with(|c| {
        if let Some(state) = plain(change, "state") {
            c.state = CampaignState::parse(&state).unwrap();
        }
        if let Some(error) = text(change, "lastError") {
            c.last_error = Some(error);
        }
        if get(change, "noLedger").is_some() {
            c.requirements = None;
        }
    });
    let saved = manager.persist(held, get(change, "cleared").is_some())?;
    Ok(held.with(|c| {
        let rows = c.requirements.as_ref().map(|l| {
            let statuses = l.rows.iter().map(|r| r.status.as_str().into());
            Value::Array(statuses.collect())
        });
        let owned = c.milestones.iter().map(|m| {
            let ids = m.spec.requirement_ids.clone();
            or_null(ids.map(|ids| Value::Array(ids.into_iter().map(Value::from).collect())))
        });
        Value::Array(vec![
            saved.into(),
            or_null(c.stop_generation),
            or_null(c.stop_requested_at),
            or_null(c.gdd_revision),
            or_null(c.requirements_unreadable),
            or_null(rows),
            Value::Array(owned.collect()),
        ])
    }))
}

/// [`set_task`], stamped as the recorder stamps each change of a task.
fn change_task(world: &World, id: &str, patch: &Value) {
    set_task(world, id, patch);
    if let Some(task) = world.tasks.borrow_mut().iter_mut().find(|t| t.id == id) {
        task.updated_at = sb_rt::date_now();
    }
}

pub(super) fn set_task(world: &World, id: &str, patch: &Value) {
    if world.task(id).is_none() {
        let task = world.new_task(id, "c1");
        world.tasks.borrow_mut().push(task);
    }
    if get(patch, "deliberate").and_then(Value::as_bool) == Some(true) {
        world.deliberate.borrow_mut().push(id.to_owned());
    }
    let mut tasks = world.tasks.borrow_mut();
    let task = tasks.iter_mut().find(|t| t.id == id).unwrap();
    if let Some(status) = plain(patch, "status") {
        task.status = match status.as_str() {
            "planning" => TaskStatus::Planning,
            "executing" => TaskStatus::Executing,
            "blocked" => TaskStatus::Blocked,
            "waiting_for_input" => TaskStatus::WaitingForInput,
            "paused" => TaskStatus::Paused,
            "completed" => TaskStatus::Completed,
            "failed" => TaskStatus::Failed,
            "cancelled" => TaskStatus::Cancelled,
            _ => TaskStatus::Pending,
        };
    }
    if let Some(said) = get(patch, "verification") {
        task.verification = Some(sb_contracts::tasks::test_verdict::TaskTestVerdict {
            tests_green: get(said, "testsGreen").and_then(Value::as_bool),
            detail: text(said, "detail").unwrap_or_default(),
            unfiltered: get(said, "unfiltered").and_then(Value::as_bool),
            failed_tests: get(said, "failedTests").map(|_| {
                list(said, "failedTests")
                    .iter()
                    .map(JsString::to_string_lossy)
                    .collect()
            }),
            failed_tests_omitted: get(said, "failedTestsOmitted").and_then(Value::as_number),
            asset_sourcing_blind: text(said, "assetSourcingBlind"),
            run_integrity: get(said, "runIntegrity")
                .and_then(sb_records::tasks::test_verdict::parse_run_integrity),
        });
    }
    if let Some(prompt) = text(patch, "prompt") {
        task.prompt = prompt;
    }
    task.parent_id = plain(patch, "parentId").or_else(|| task.parent_id.take());
    task.result = text(patch, "result").or_else(|| task.result.take());
    task.error = text(patch, "error").or_else(|| task.error.take());
    match plain(patch, "cancelReason").as_deref() {
        Some("user") => task.cancel_reason = Some(TaskCancelReason::User),
        Some("superseded") => task.cancel_reason = Some(TaskCancelReason::Superseded),
        _ => {}
    }
}

fn run(case: &Case) -> Outcome {
    let scenario = case.input.clone();
    Outcome::Ok(sb_rt::run(play(scenario, false)).unwrap())
}

#[test]
fn the_manager_does_as_the_original() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM2/manager.json");
    assert_replay(&path, run);
}

#[path = "tests_held_out.rs"]
mod held_out;

#[path = "tests_settle.rs"]
mod settle;

#[path = "tests_w12_order.rs"]
mod w12_order;

#[path = "tests_w12_branches.rs"]
mod w12_branches;

#[path = "tests_w12_damaged_manager.rs"]
mod w12_damaged_manager;

#[path = "tests_ported.rs"]
mod ported;

/// Set in the process that compares the log lines: a process has one logger, so they are
/// compared in one of their own.
const LOG_RUN: &str = "SB_CAMPAIGN_MANAGER_LOGS";

fn captured(lines: Vec<CapturedLine>) -> Value {
    Value::Array(
        lines
            .into_iter()
            .map(|line| {
                Value::Array(vec![
                    line.level.into(),
                    line.message.as_str().into(),
                    Value::Object(line.meta),
                ])
            })
            .collect(),
    )
}

/// The lines without what the two runs cannot share. The virtual clock starts on the day the
/// test runs, so the day of a masked time differs. And a `restart` step ends the recorder's
/// timers with the old manager, which this one cannot: the old manager's revival finds its
/// store closed and says so.
fn comparable(lines: &Value) -> String {
    let orphaned = |line: &Value| {
        sb_js::json::stringify(line)
            .unwrap()
            .contains(r#""Campaign self-revival failed",{"id":"#)
            && sb_js::json::stringify(line)
                .unwrap()
                .contains("The database connection is not open")
    };
    let kept = lines.as_array().unwrap().iter().filter(|l| !orphaned(l));
    let text = sb_js::json::stringify(&Value::Array(kept.cloned().collect())).unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&MASKED_DAY.sub(&units, "<day>T<clock>").unwrap())
}

js_regex!(MASKED_DAY, r"\d{4}-\d\d-\d\dT<clock>", "g");

#[test]
fn the_manager_logs_what_the_original_logs() {
    let Ok(log) = std::env::var(LOG_RUN) else {
        let dir = TempDir::new().unwrap();
        let name =
            "campaign::campaign_manager::tests_manager::the_manager_logs_what_the_original_logs";
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(LOG_RUN, format!("{}/manager.log", dir.path()))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        return;
    };
    sb_log::logger::create_logger_with_console("info", &log, Box::new(std::io::sink())).unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM2/manager.json");
    let mut differing = Vec::new();
    for case in sb_replay::load(&path).unwrap() {
        let recorded = case.input.get("logs").and_then(Value::as_array).unwrap();
        let steps = sb_rt::run(play(case.input.clone(), false)).unwrap();
        for (i, (step, recorded)) in steps.as_array().unwrap().iter().zip(recorded).enumerate() {
            let actual = comparable(step.get("logs").unwrap());
            let recorded = comparable(recorded);
            if actual != recorded {
                differing.push(format!(
                    "{} step {i}\n  ts   {recorded}\n  rust {actual}",
                    case.name
                ));
            }
        }
    }
    assert!(
        differing.is_empty(),
        "{} steps log differently:\n{}",
        differing.len(),
        differing[..differing.len().min(8)].join("\n")
    );
}
