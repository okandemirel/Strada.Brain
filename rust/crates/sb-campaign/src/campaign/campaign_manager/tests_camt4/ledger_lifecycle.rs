//! `src/campaign/campaign-ledger-lifecycle.test.ts`: the ledger is read at plan time from the
//! approved text, built once for a campaign that was already running when the scope gate
//! arrived, and read again when a person amends the GDD. Every document here is invented.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance_prompt::rows_judged_for;
use sb_acceptance::campaign::model::{Campaign, CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_identity::{
    RequirementIdentity, decode_identities, decode_requirement, encode_requirement,
};
use sb_acceptance::campaign::requirement_ledger::{LedgerReadOptions, build_ledger};
use sb_acceptance::campaign::requirement_rows::OwnerCandidate;
use sb_acceptance::campaign::scope_types::{
    AcceptanceCheckRef, RequirementBounds, RequirementRow, RequirementSource, RequirementStatus,
    RowOutcome, RowResult,
};
use sb_acceptance::campaign::types::{MilestoneLadder, MilestonePlan, PlannedLadder};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::super::commands::CampaignContext;
use super::super::gdd_repository::sha256_of;
use super::super::ledger_pass::{PASS_FAULT, READ_FAULT};
use super::super::planning::CampaignPlanning;
use super::super::stubs_cam4::LedgerOutcome;
use super::super::tasks::{CampaignTasks, SettleListener};
use super::{
    CampaignCell, CampaignManager, CampaignManagerOptions, CampaignMessenger, Rig, js, lossy,
    matches, milestone, run_test, wait_for, write,
};
use crate::Error;
use crate::campaign::campaign_manager::retry_policy::repairs_for_requirement;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
    split_gdd_sections,
};

/// An invented design document: labelled rules (LD-4 never defined), a screen, a KPI.
const APPROVED: &str = concat!(
    "# Lantern Drift — Game Design Document\n",
    "\n",
    "## 1. Overview\n",
    "A raft drifts down a slow river at night, carrying lanterns.\n",
    "\n",
    "## 2. Core Rules\n",
    "LD-1: The player must tap the lantern to light the next buoy.\n",
    "LD-2: A buoy must stay lit for 8 seconds.\n",
    "LD-3: The raft holds at most 4 passengers.\n",
    "LD-5: A capsized raft must respawn at the last lit buoy.\n",
    "\n",
    "## 3. Screens\n",
    "### 3.1 Harbour Menu\n",
    "The harbour menu must show a Cast Off button.\n",
    "\n",
    "## 4. KPI Targets\n",
    "Day-7 retention must be at least 20%.\n",
);

/// What a worker left on disk: a rule nobody approved.
fn edited_on_disk() -> String {
    APPROVED.replace(
        "LD-5: A capsized raft must respawn at the last lit buoy.",
        "LD-5: A capsized raft must respawn at the last lit buoy.\nLD-6: The raft must never leave the river channel.",
    )
}

/// The amendment a person approves: LD-1 reworded cosmetically, LD-2's number changed.
fn amended() -> String {
    APPROVED
        .replace(
            "LD-1: The player must tap the lantern to light the next buoy.",
            "LD-1: The player must TAP the lantern, to light the next buoy!",
        )
        .replace(
            "LD-2: A buoy must stay lit for 8 seconds.",
            "LD-2: A buoy must stay lit for 11 seconds.",
        )
}

/// The add-only pass's model: quotes the overview verbatim, once per call.
const MODEL_REPLY: &str = r#"{"rows":[{"requirement":"a raft drifts down a slow river at night carrying lanterns","quote":"A raft drifts down a slow river at night, carrying lanterns."}]}"#;

type Asked = Pin<Box<dyn Future<Output = Result<String, Error>>>>;
type Ask = Rc<dyn Fn() -> Asked>;

fn model_reply() -> Ask {
    Rc::new(|| Box::pin(async { Ok(MODEL_REPLY.to_owned()) }))
}

/// A model that has been asked and has not answered.
fn unanswered() -> Ask {
    Rc::new(|| Box::pin(std::future::pending()))
}

struct LifePlanner {
    ask: Ask,
    calls: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for LifePlanner {
    async fn plan_milestones(
        &self,
        _gdd_text: &JsString,
        _gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        _scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        let plan = |title: &str, prompt: &str, section: &str| MilestonePlan {
            title: js(title),
            prompt: js(prompt),
            covered_sections: vec![js(section)],
            deliverables: Vec::new(),
        };
        Ok(PlannedLadder {
            ladder: MilestoneLadder {
                milestones: vec![
                    plan(
                        "Sprint A — Rules",
                        "build the core rules, capture a frame",
                        "Core Rules",
                    ),
                    plan(
                        "Sprint B — Screens",
                        "build the screens, capture a frame",
                        "Screens",
                    ),
                ],
                excluded: Vec::new(),
            },
            uncovered_sections: Vec::new(),
            total_sections: 0.0,
            min_milestones: 1.0,
            max_milestones: 20.0,
        })
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        self.calls.set(self.calls.get() + 1);
        (self.ask)().await.map(|t| js(&t))
    }

    async fn resolve_coverage_gaps(
        &self,
        _gdd_text: &JsString,
        _requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        Err(Error::new("no resolver"))
    }

    async fn audit_coverage(
        &self,
        _gdd_text: &JsString,
        _milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        Ok(Vec::new())
    }
}

/// The test's task manager: settled tasks stay as they settled, and a cancel says why.
#[derive(Default)]
struct LifeTasks {
    rows: RefCell<BTreeMap<String, Task>>,
    submitted: RefCell<Vec<JsString>>,
}

impl LifeTasks {
    fn submitted(&self) -> usize {
        self.submitted.borrow().len()
    }

    fn prompt(&self, at: usize) -> String {
        lossy(&self.submitted.borrow()[at])
    }

    fn put(&self, id: &str, status: TaskStatus, reason: Option<TaskCancelReason>) {
        let mut task = task(id, status);
        task.created_at = sb_rt::date_now() - 60_000.0;
        task.cancel_reason = reason;
        self.rows.borrow_mut().insert(id.to_owned(), task);
    }
}

fn task(id: &str, status: TaskStatus) -> Task {
    let now = sb_rt::date_now();
    Task {
        id: id.to_owned(),
        chat_id: "chat-1".into(),
        channel_type: "cli".into(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: JsString::new(),
        status,
        prompt: JsString::new(),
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
    }
}

impl CampaignTasks for LifeTasks {
    fn submit(
        &self,
        _chat_id: &str,
        _channel_type: &str,
        prompt: &JsString,
        _options: SubmitOptions,
    ) -> Result<Task, AppError> {
        let id = format!("task_{}", self.submitted() + 1);
        let task = task(&id, TaskStatus::Executing);
        self.rows.borrow_mut().insert(id, task.clone());
        self.submitted.borrow_mut().push(prompt.clone());
        Ok(task)
    }

    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.rows.borrow().get(task_id).cloned())
    }

    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.get_status(task_id)
    }

    fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<String>, AppError> {
        Ok(Some(task_id.to_owned()))
    }

    fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, AppError> {
        Ok(root_id == task_id)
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

    fn cancel(&self, task_id: &str, reason: Option<TaskCancelReason>) -> Result<bool, AppError> {
        let mut rows = self.rows.borrow_mut();
        match rows.get_mut(task_id) {
            Some(task)
                if !matches!(
                    task.status,
                    TaskStatus::Cancelled | TaskStatus::Completed | TaskStatus::Failed
                ) =>
            {
                task.status = TaskStatus::Cancelled;
                task.cancel_reason = reason;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn resume_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn retry_task(&self, _task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }

    fn prior_progress_summary(&self, _task_id: &str) -> Result<JsString, AppError> {
        Ok(JsString::new())
    }

    fn on(&self, _event: &'static str, _listener: SettleListener) -> u64 {
        1
    }

    fn off(&self, _event: &'static str, _id: u64) {}
}

/// `build(mode, extra, ask)`: a project, its store and a manager over them.
struct Life {
    rig: Rig,
    mode: ScopeGateMode,
    planner: Rc<LifePlanner>,
    tasks: Rc<LifeTasks>,
    messenger: Option<CampaignMessenger>,
    manager: Rc<CampaignManager>,
}

fn options(
    rig: &Rig,
    mode: ScopeGateMode,
    planner: &Rc<LifePlanner>,
    tasks: &Rc<LifeTasks>,
    messenger: Option<&CampaignMessenger>,
) -> CampaignManagerOptions {
    let mut options = rig.options();
    options.planner = planner.clone();
    options.task_manager = tasks.clone();
    if let Some(messenger) = messenger {
        options.messenger = messenger.clone();
    }
    options.scope_gate_mode = Some(mode);
    options.retry_adoption_grace_ms = Some(10.0);
    options.completed_settle_delay_ms = Some(0.0);
    options
}

fn build_with(mode: ScopeGateMode, ask: Ask, messenger: Option<CampaignMessenger>) -> Life {
    let rig = Rig::new("project");
    std::fs::create_dir_all(rig.path("docs")).unwrap();
    let planner = Rc::new(LifePlanner {
        ask,
        calls: Cell::new(0),
    });
    let tasks: Rc<LifeTasks> = Rc::default();
    let manager = CampaignManager::new(options(&rig, mode, &planner, &tasks, messenger.as_ref()));
    Life {
        rig,
        mode,
        planner,
        tasks,
        messenger,
        manager,
    }
}

fn build(mode: ScopeGateMode) -> Life {
    build_with(mode, model_reply(), None)
}

impl Life {
    fn write_gdd(&self, text: &str) {
        write(self.rig.path("docs/GDD.md"), text);
    }

    fn messages(&self) -> Vec<String> {
        self.rig
            .told
            .borrow()
            .iter()
            .map(|(_, t)| t.clone())
            .collect()
    }

    fn message(&self, holds: impl Fn(&str) -> bool) -> String {
        self.messages()
            .into_iter()
            .find(|m| holds(m))
            .unwrap_or_default()
    }

    /// The process starting again over the same store and tasks: the boot resume, nothing else.
    async fn restart(&self) -> Rc<CampaignManager> {
        let next = CampaignManager::new(options(
            &self.rig,
            self.mode,
            &self.planner,
            &self.tasks,
            self.messenger.as_ref(),
        ));
        next.resume_active().await.unwrap();
        next
    }

    fn start(&self) -> String {
        let ctx = CampaignContext {
            chat_id: "chat-1".into(),
            channel_type: "cli".into(),
            user_id: "owner-1".into(),
            conversation_id: None,
        };
        let campaign = self
            .manager
            .start_from_gdd(&ctx, &js(APPROVED), Some("docs/GDD.md"))
            .unwrap();
        campaign.with(|c| c.id.clone())
    }

    async fn submitted_once(&self) {
        let tasks = self.tasks.clone();
        wait_for("the first sprint", || tasks.submitted() == 1).await;
    }

    async fn asked(&self) {
        let planner = self.planner.clone();
        wait_for("the model", || planner.calls.get() > 0).await;
    }

    fn held(&self, id: &str) -> CampaignCell {
        CampaignCell::new(self.rig.get(id))
    }

    async fn revive(&self) -> bool {
        self.manager
            .revive_by_command("chat-1", None)
            .await
            .unwrap()
    }

    fn amend(&self, id: &str) -> Option<String> {
        self.manager.amend_approved_gdd(id).unwrap().map(|a| a.hash)
    }

    async fn ensure_ledger(&self, held: &CampaignCell) -> LedgerOutcome {
        self.manager.ensure_ledger(held).await.unwrap()
    }

    fn persist(&self, held: &CampaignCell) -> bool {
        self.manager.persist(held, false).unwrap()
    }

    fn submit_now(&self, id: &str) {
        self.manager
            .submit_current_milestone(&self.held(id), None)
            .unwrap();
    }
}

fn by_label(rows: &[RequirementRow], label: &str) -> RequirementRow {
    rows.iter()
        .find(|r| {
            r.label
                .as_ref()
                .is_some_and(|l| l.to_string_lossy() == label)
        })
        .unwrap_or_else(|| {
            let held: Vec<String> = rows
                .iter()
                .map(|r| lossy(r.label.as_ref().unwrap_or(&r.text)))
                .collect();
            panic!("no row {label}: {}", held.join(" | "))
        })
        .clone()
}

fn rows_of(campaign: &Campaign) -> &[RequirementRow] {
    &campaign.requirements.as_ref().unwrap().rows
}

fn starting<'a>(rows: &'a [RequirementRow], prefix: &str) -> Option<&'a RequirementRow> {
    rows.iter().find(|r| lossy(&r.text).starts_with(prefix))
}

fn with_text<'a>(rows: &'a [RequirementRow], text: &str) -> &'a RequirementRow {
    rows.iter().find(|r| lossy(&r.text) == text).unwrap()
}

fn owned(rows: &[RequirementRow], owner: &str) -> Vec<String> {
    rows.iter()
        .filter(|r| r.owner.as_deref() == Some(owner))
        .map(|r| r.rid.clone())
        .collect()
}

fn ids_of(campaign: &Campaign, at: usize) -> Vec<String> {
    campaign.milestones[at]
        .spec
        .requirement_ids
        .clone()
        .unwrap_or_default()
}

fn judged(campaign: &Campaign) -> Vec<String> {
    rows_judged_for(
        campaign.requirements.as_ref().unwrap(),
        &campaign.milestones[1],
    )
    .iter()
    .map(|r| r.rid.clone())
    .collect()
}

fn chunks_of(text: &str) -> usize {
    split_gdd_sections(&js(text), None, None).unwrap().len()
}

#[test]
fn shadow_every_planned_milestone_gets_its_rows_and_the_chat_is_told_the_counts() {
    run_test(async {
        let life = build(ScopeGateMode::Shadow);
        let id = life.start();
        life.submitted_once().await;

        let campaign = life.rig.get(&id);
        let ledger = campaign.requirements.as_ref().unwrap();
        assert_eq!(ledger.gdd_sha256, sha256_of(&js(APPROVED)));
        assert_eq!(ledger.gdd_revision, 1.0);
        let rows = &ledger.rows;
        for label in ["LD-1", "LD-2", "LD-3", "LD-5"] {
            assert_eq!(by_label(rows, label).owner.as_deref(), Some("m1"));
        }
        assert_eq!(
            starting(rows, "The harbour menu must show")
                .unwrap()
                .owner
                .as_deref(),
            Some("m2")
        );
        // The milestone's list is the ledger's own ownership, in GDD order.
        assert_eq!(ids_of(&campaign, 0), owned(rows, "m1"));
        assert_eq!(ids_of(&campaign, 1), owned(rows, "m2"));
        // The model may only ADD, quoting the document; its row is queued.
        let added: Vec<&RequirementRow> = rows
            .iter()
            .filter(|r| r.source == RequirementSource::LlmAdded)
            .collect();
        assert_eq!(
            added.iter().map(|r| lossy(&r.text)).collect::<Vec<_>>(),
            ["A raft drifts down a slow river at night, carrying lanterns."]
        );
        assert_eq!(added[0].owner, None);
        assert_eq!(ledger.llm_added, 1.0);
        assert_eq!(ledger.model_pass_revision, Some(1.0));
        assert!(life.planner.calls.get() > 0);
        assert!(life.planner.calls.get() <= chunks_of(APPROVED));
        assert!(
            ledger
                .numbering_gaps
                .iter()
                .flat_map(|g| g.missing.iter())
                .any(|m| lossy(m) == "LD-4")
        );

        life.told_of("Milestone ladder ready").await;
        let announcement = life.message(|m| m.contains("Milestone ladder ready"));
        assert!(matches(
            &announcement,
            r"row\(s\) read from the approved GDD",
            ""
        ));
        assert!(matches(&announcement, "queued with no owner: 1", ""));
        assert!(announcement.contains("LD-4"));
        assert!(matches(&announcement, "aspiration", ""));
    });
}

impl Life {
    /// The announcement is sent once the ladder is stored.
    async fn told_of(&self, part: &str) {
        let told = self.rig.told.clone();
        wait_for(part, || told.borrow().iter().any(|(_, t)| t.contains(part))).await;
    }
}

#[test]
fn off_nothing_is_read_and_no_model_call_is_made() {
    run_test(async {
        let life = build(ScopeGateMode::Off);
        let id = life.start();
        life.submitted_once().await;

        let campaign = life.rig.get(&id);
        assert!(campaign.requirements.is_none());
        assert!(
            campaign
                .milestones
                .iter()
                .all(|m| m.spec.requirement_ids.is_none())
        );
        assert_eq!(life.planner.calls.get(), 0);
        life.told_of("Milestone ladder ready").await;
        let announcement = life.message(|m| m.contains("Milestone ladder ready"));
        assert!(!matches(&announcement, "approved GDD", ""));
        assert!(announcement.ends_with("Sprint 1 starts now."));
    });
}

/// A campaign that was running before the gate: m1 green, m2 failed, a repair sprint, a queue.
fn in_flight(life: &Life, queued: &JsString) -> Campaign {
    let now = sb_rt::date_now();
    let sprint = |id: &str, extra: &str| {
        milestone(&format!(
            r#"{{"id":"{id}","title":"Sprint {id}","prompt":"build {id}, capture a frame",{extra}}}"#
        ))
    };
    let gap = sb_js::json::stringify(&sb_js::json::Value::String(queued.clone())).unwrap();
    let mut campaign = life
        .rig
        .campaign("campaign_ledger_upgrade", CampaignState::Failed);
    campaign.user_id = "owner-1".into();
    campaign.gdd_path = Some("docs/GDD.md".into());
    campaign.gdd_text = Some(js(APPROVED));
    campaign.milestones = vec![
        sprint(
            "m1",
            r#""status":"green","attempts":1,"coveredSections":["Core Rules"]"#,
        ),
        sprint(
            "m2",
            r#""status":"failed","attempts":2,"coveredSections":["Screens"]"#,
        ),
        milestone(&format!(
            r#"{{"id":"mcov1","title":"Coverage completion 1.1 — raft capacity","prompt":"build mcov1, capture a frame","status":"failed","attempts":2,"coverageGap":{gap}}}"#
        )),
    ];
    campaign.current_milestone = 1.0;
    campaign.created_at = now - 60_000.0;
    campaign.updated_at = now - 60_000.0;
    campaign.last_error = Some(js("Sprint m2 failed"));
    campaign.delivery.pending_coverage_gaps = Some(vec![queued.clone(), js("Shop: absent")]);
    campaign.delivery.delivery_revives = Some(2.0);
    campaign.delivery.delivery_proofs_signature = Some(js("old-proofs"));
    campaign
}

/// A queued requirement from before the ledger, worded as the GDD words LD-3.
fn queued() -> JsString {
    encode_requirement(&RequirementIdentity {
        id: "req-900-0123456789ab".into(),
        text: js("LD-3: The raft holds at most 4 passengers."),
        lineage: "req-900-0123456789ab".into(),
        gdd_sha256: None,
        gdd_revision: None,
        supersedes: None,
        evidence_carried: None,
        carried_at_revision: None,
        reopened: None,
    })
    .unwrap()
}

/// The in-flight campaign, stored.
fn seeded(life: &Life) -> Campaign {
    let seed = in_flight(life, &queued());
    life.rig.save(&seed);
    seed
}

#[test]
fn on_built_from_the_approved_text_with_legacy_greens_and_the_queue_carried() {
    run_test(async {
        let life = build(ScopeGateMode::On);
        life.write_gdd(&edited_on_disk());
        let queued = queued();
        let before = seeded(&life);
        let repairs_before = repairs_for_requirement(&before.milestones, &queued).unwrap();
        assert_eq!(repairs_before, 1);

        assert!(life.revive().await);

        let campaign = life.rig.get(&before.id);
        let ledger = campaign.requirements.clone().unwrap();
        // THE APPROVED TEXT, not the disk copy a worker edited.
        assert_eq!(ledger.gdd_sha256, sha256_of(&js(APPROVED)));
        assert!(
            !ledger
                .rows
                .iter()
                .any(|r| lossy(&r.text).contains("never leave the river"))
        );
        assert_eq!(campaign.gdd_sha256, Some(sha256_of(&js(APPROVED))));
        assert_eq!(campaign.gdd_revision, Some(1.0));
        // A green from before the gate keeps its status and says how it was judged.
        assert_eq!(campaign.milestones[0].status, MilestoneStatus::Green);
        assert_eq!(
            campaign.milestones[0]
                .evidence
                .judgement_basis
                .map(|b| b.as_str()),
            Some("legacy")
        );
        assert!(campaign.milestones[1].evidence.judgement_basis.is_none());
        // Owners from coveredSections; the repair sprint owns nothing it was not planned to.
        assert_eq!(ids_of(&campaign, 0), owned(&ledger.rows, "m1"));
        assert!(campaign.milestones[2].spec.requirement_ids.is_none());
        // THE QUEUE: no new identities, and the row is the queued requirement.
        assert_eq!(
            campaign.delivery.pending_coverage_gaps,
            before.delivery.pending_coverage_gaps
        );
        assert_eq!(
            decode_identities(campaign.delivery.pending_coverage_gaps.as_ref().unwrap()).unwrap(),
            decode_identities(before.delivery.pending_coverage_gaps.as_ref().unwrap()).unwrap()
        );
        let ld3 = by_label(&ledger.rows, "LD-3");
        assert_eq!(ld3.rid, "req-900-0123456789ab");
        assert_eq!(
            decode_requirement(ld3.encoded.clone())
                .unwrap()
                .identity
                .map(|i| i.lineage)
                .as_deref(),
            Some("req-900-0123456789ab")
        );
        assert_eq!(
            repairs_for_requirement(&campaign.milestones, &ld3.encoded).unwrap(),
            repairs_before
        );
        // The delivery counters start again, once.
        assert_eq!(campaign.delivery.delivery_revives, None);
        assert_eq!(campaign.delivery.delivery_proofs_signature, None);
        assert!(campaign.scope_gate_since.unwrap() > 0.0);
        assert!(life.planner.calls.get() > 0);
        assert!(life.planner.calls.get() <= chunks_of(APPROVED));
        assert!(life.messages().iter().any(|m| matches(
            m,
            r"row\(s\) read from the approved GDD",
            ""
        )));
        // The add-only pass ran after the submit, and what it added is the stored campaign's.
        assert_eq!(ledger.model_pass_revision, Some(1.0));
        assert_eq!(ledger.llm_added, 1.0);
        assert!(
            life.messages()
                .iter()
                .any(|m| m.contains("add-only pass over the GDD added 1 row(s)"))
        );

        // ONCE: a later settle neither rebuilds, nor asks again, nor resets the counters.
        let calls = life.planner.calls.get();
        life.rig.change(&before.id, |c| {
            c.delivery.delivery_revives = Some(3.0);
            c.delivery.delivery_proofs_signature = Some(js("new-proofs"));
        });
        let again = life.ensure_ledger(&life.held(&before.id)).await;
        assert!(!again.changed);
        assert_eq!(life.planner.calls.get(), calls);
        let after = life.rig.get(&before.id);
        assert_eq!(after.delivery.delivery_revives, Some(3.0));
        assert_eq!(
            after.delivery.delivery_proofs_signature,
            Some(js("new-proofs"))
        );
        assert_eq!(
            after.requirements.as_ref().unwrap().extracted_at_ms,
            ledger.extracted_at_ms
        );
    });
}

#[test]
fn shadow_the_ledger_is_built_and_nothing_a_decision_reads_changes() {
    run_test(async {
        let life = build(ScopeGateMode::Shadow);
        life.write_gdd(APPROVED);
        let before = seeded(&life);

        assert!(life.revive().await);

        let campaign = life.rig.get(&before.id);
        assert!(campaign.requirements.is_some());
        assert_eq!(campaign.delivery.delivery_revives, Some(2.0));
        assert_eq!(
            campaign.delivery.delivery_proofs_signature,
            Some(js("old-proofs"))
        );
        assert_eq!(campaign.scope_gate_since, None);
        assert_eq!(
            campaign.delivery.pending_coverage_gaps,
            before.delivery.pending_coverage_gaps
        );
    });
}

#[test]
fn the_revived_sprint_is_submitted_before_the_model_is_asked() {
    run_test(async {
        let life = build_with(ScopeGateMode::Shadow, unanswered(), None);
        life.write_gdd(APPROVED);
        let mut seed = in_flight(&life, &queued());
        seed.milestones[1].evidence.task_id = Some("task_old".into());
        life.tasks.put("task_old", TaskStatus::Failed, None);
        life.rig.save(&seed);

        let manager = life.manager.clone();
        let _revive = sb_rt::start(async move {
            let _ = manager.revive_by_command("chat-1", None).await;
        });
        life.asked().await;

        // While the model is asked, the store already holds the revived sprint's task.
        let during = life.rig.get(&seed.id);
        assert_eq!(during.state, CampaignState::Executing);
        assert_eq!(life.tasks.submitted(), 1);
        assert_eq!(
            during.milestones[1].evidence.task_id.as_deref(),
            Some("task_1")
        );
        assert_eq!(during.milestones[1].budgets.attempts, 1.0);
        assert!(during.requirements.is_some());
        assert!(
            life.messages()
                .iter()
                .any(|m| m.starts_with("Reviving the campaign"))
        );

        // The process stops here and starts again: the live sprint is adopted.
        life.restart().await;
        let after = life.rig.get(&seed.id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(
            after.milestones[1].evidence.task_id.as_deref(),
            Some("task_1")
        );
        assert_eq!(after.milestones[1].budgets.attempts, 1.0);
        assert_eq!(life.tasks.submitted(), 1);
        assert_eq!(
            lossy(&after.milestones[1].spec.prompt),
            "build m2, capture a frame"
        );
    });
}

#[test]
fn a_restart_during_the_add_only_pass_does_not_undo_a_revive_of_a_stopped_campaign() {
    run_test(async {
        let life = build_with(ScopeGateMode::Shadow, unanswered(), None);
        life.write_gdd(APPROVED);
        let mut seed = in_flight(&life, &queued());
        seed.milestones[1].evidence.task_id = Some("task_old".into());
        seed.last_error = Some(js("NOT DELIVERED — Sprint m2 was cancelled"));
        seed.delivery.delivery_reported = Some(true);
        life.tasks.put(
            "task_old",
            TaskStatus::Cancelled,
            Some(TaskCancelReason::User),
        );
        life.rig.save(&seed);

        let manager = life.manager.clone();
        let _revive = sb_rt::start(async move {
            let _ = manager
                .try_handle_revive("chat-1", &js("kampanya devam"), Some("owner-1"), None)
                .await;
        });
        life.asked().await;

        life.restart().await;
        let after = life.rig.get(&seed.id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(after.milestones[1].status, MilestoneStatus::Running);
        assert_eq!(
            after.milestones[1].evidence.task_id.as_deref(),
            Some("task_1")
        );
        assert!(
            !life
                .messages()
                .iter()
                .any(|m| m.contains("was cancelled, so the campaign stops here"))
        );
    });
}

#[test]
fn a_result_recorded_while_the_add_only_pass_runs_is_kept() {
    run_test(async {
        let answered: sb_rt::Task<()> = sb_rt::Task::pending();
        let waits = answered.clone();
        let ask: Ask = Rc::new(move || {
            let waits = waits.clone();
            Box::pin(async move {
                waits.await;
                Ok(MODEL_REPLY.to_owned())
            })
        });
        let life = build_with(ScopeGateMode::Shadow, ask, None);
        life.write_gdd(APPROVED);
        let seed = seeded(&life);

        let manager = life.manager.clone();
        let revived =
            sb_rt::start(async move { manager.revive_by_command("chat-1", None).await.unwrap() });
        life.asked().await;
        // A settle records LD-1's result while the model is asked.
        let settled = life.held(&seed.id);
        settled.with(|c| {
            for row in &mut c.requirements.as_mut().unwrap().rows {
                if row.label.as_ref().is_some_and(|l| lossy(l) == "LD-1") {
                    row.status = RequirementStatus::Passing;
                    row.last = Some(result("rev-b", 7.0));
                }
            }
        });
        assert!(life.persist(&settled));
        answered.settle(());
        assert!(revived.await);

        let after = life.rig.get(&seed.id);
        let ld1 = by_label(rows_of(&after), "LD-1");
        assert_eq!(ld1.status, RequirementStatus::Passing);
        assert_eq!(ld1.last.map(|l| l.revision).as_deref(), Some("rev-b"));
        assert_eq!(
            after.requirements.as_ref().unwrap().model_pass_revision,
            None
        );
        assert!(
            !rows_of(&after)
                .iter()
                .any(|r| r.source == RequirementSource::LlmAdded)
        );
        assert!(
            !life
                .messages()
                .iter()
                .any(|m| m.contains("add-only pass over the GDD added"))
        );
    });
}

fn result(revision: &str, at_ms: f64) -> RowResult {
    RowResult {
        revision: revision.into(),
        run_id: None,
        at_ms,
        outcome: RowOutcome::Pass,
        detail: js("passed"),
        compiled_before: None,
        check_sha: None,
        passed_with: None,
    }
}

#[test]
fn a_row_the_pass_gives_the_running_sprint_is_not_judged_on_that_attempt() {
    run_test(async {
        let line = "A lighthouse glows on the harbour menu's far shore.";
        let doc = APPROVED.replace(
            "The harbour menu must show a Cast Off button.",
            &format!("The harbour menu must show a Cast Off button.\n{line}"),
        );
        let reply = format!(
            r#"{{"rows":[{{"requirement":"a lighthouse glows on the harbour menu far shore","quote":"{line}"}}]}}"#
        );
        let ask: Ask = Rc::new(move || {
            let reply = reply.clone();
            Box::pin(async move { Ok(reply) })
        });
        let life = build_with(ScopeGateMode::On, ask, None);
        life.write_gdd(&doc);
        let mut seed = in_flight(&life, &queued());
        seed.gdd_text = Some(js(&doc));
        life.rig.save(&seed);

        assert!(life.revive().await);

        let campaign = life.rig.get(&seed.id);
        let running = campaign.milestones[1].clone();
        let added = with_text(rows_of(&campaign), line).clone();
        assert_eq!(added.source, RequirementSource::LlmAdded);
        assert_eq!(added.owner.as_deref(), Some("m2"));
        // The prompt the sprint runs on was built before the pass read the row…
        assert_eq!(life.tasks.submitted(), 1);
        assert!(!life.tasks.prompt(0).contains(line));
        // …so this attempt is judged on what that prompt showed, and the chat says why.
        let shown = judged(&campaign);
        assert!(!shown.contains(&added.rid));
        assert!(!shown.is_empty());
        let title = lossy(&running.spec.title);
        assert!(
            life.messages()
                .iter()
                .any(|m| m.contains("not judged on them") && m.contains(&title))
        );

        // The next submit shows the row, and from then on the sprint is judged on it.
        life.submit_now(&seed.id);
        assert!(life.tasks.prompt(1).contains(line));
        assert!(judged(&life.rig.get(&seed.id)).contains(&added.rid));
    });
}

#[test]
fn an_amendment_read_while_the_sprint_runs_keeps_a_cosmetic_rewording_judged() {
    run_test(async {
        let cast_off = "The harbour menu must show a Cast Off button.";
        let docks = "The harbour menu must list 3 docks.";
        let doc = APPROVED.replace(cast_off, &format!("{cast_off}\n{docks}"));
        let amended = doc
            .replace(cast_off, "The harbour menu MUST show a Cast Off button!")
            .replace(
                docks,
                "The harbour menu must list 5 docks.\nThe harbour menu must ring a bell when a raft docks.",
            );
        let life = build(ScopeGateMode::Shadow);
        life.write_gdd(&doc);
        let mut seed = in_flight(&life, &queued());
        seed.gdd_text = Some(js(&doc));
        life.rig.save(&seed);
        assert!(life.revive().await);
        let before = life.rig.get(&seed.id);
        let shown_cast_off = with_text(rows_of(&before), cast_off).clone();
        assert_eq!(shown_cast_off.owner.as_deref(), Some("m2"));
        assert!(life.tasks.prompt(0).contains(cast_off));
        assert!(life.tasks.prompt(0).contains(docks));

        life.write_gdd(&amended);
        let handled = life
            .manager
            .try_handle_amendment("chat-1", &js("amend gdd"), Some("owner-1"))
            .await
            .unwrap();
        assert!(handled);

        let campaign = life.rig.get(&seed.id);
        let rows = rows_of(&campaign);
        let reworded = with_text(rows, "The harbour menu MUST show a Cast Off button!");
        let five_docks = with_text(rows, "The harbour menu must list 5 docks.");
        let bell = with_text(rows, "The harbour menu must ring a bell when a raft docks.");
        assert_ne!(reworded.rid, shown_cast_off.rid);
        for row in [reworded, five_docks, bell] {
            assert_eq!(row.owner.as_deref(), Some("m2"));
        }
        let judged = judged(&campaign);
        // The same ask the prompt showed, under a new id…
        assert!(judged.contains(&reworded.rid));
        // …while a changed ask and a new sentence were never on it.
        assert!(!judged.contains(&five_docks.rid));
        assert!(!judged.contains(&bell.rid));
        let told = life.message(|m| m.starts_with("GDD amendment acknowledged"));
        assert!(told.contains(
            "2 row(s) of **Sprint m2** were not in the prompt its running attempt was sent with"
        ));
        assert!(told.contains("not judged on them"));
    });
}

#[test]
fn the_revived_sprint_is_submitted_before_the_chat_is_told() {
    run_test(async {
        let told: Rc<RefCell<Vec<String>>> = Rc::default();
        let heard = told.clone();
        // The channel takes the revive's message and never answers.
        let messenger: CampaignMessenger = Rc::new(move |_, text| {
            let text = text.to_string_lossy();
            let hangs = text.starts_with("Reviving the campaign");
            heard.borrow_mut().push(text);
            Box::pin(async move {
                if hangs {
                    std::future::pending::<()>().await;
                }
                Ok(())
            })
        });
        let life = build_with(ScopeGateMode::Shadow, model_reply(), Some(messenger));
        life.write_gdd(APPROVED);
        let seed = seeded(&life);

        let manager = life.manager.clone();
        let _revive = sb_rt::start(async move {
            let _ = manager.revive_by_command("chat-1", None).await;
        });
        wait_for("the revive's message", || {
            told.borrow()
                .iter()
                .any(|m| m.starts_with("Reviving the campaign"))
        })
        .await;

        assert_eq!(life.tasks.submitted(), 1);
        let during = life.rig.get(&seed.id);
        assert_eq!(during.state, CampaignState::Executing);
        assert_eq!(during.milestones[1].status, MilestoneStatus::Running);
        assert_eq!(
            during.milestones[1].evidence.task_id.as_deref(),
            Some("task_1")
        );
        assert_eq!(during.milestones[1].budgets.attempts, 1.0);
    });
}

#[test]
fn a_revive_parked_for_an_outage_asks_no_model() {
    use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
    run_test(async {
        set_live_chain_member_names(&["claude".to_owned()]);
        let life = build(ScopeGateMode::On);
        life.write_gdd(APPROVED);
        let seed = seeded(&life);
        life.rig.health.record_overloaded("claude", "quota wall");

        assert!(life.revive().await);

        let parked = life.rig.get(&seed.id);
        set_live_chain_member_names(&[]);
        assert_eq!(parked.state, CampaignState::Failed);
        assert!(parked.auto_revive_at.unwrap() > sb_rt::date_now());
        assert_eq!(life.tasks.submitted(), 0);
        // The rows are read without a model; the pass is owed to the revive that runs a sprint.
        assert!(parked.requirements.is_some());
        assert_eq!(
            parked.requirements.as_ref().unwrap().model_pass_revision,
            None
        );
        assert_eq!(life.planner.calls.get(), 0);
        let messages = life.messages();
        assert!(!messages.iter().any(|m| m.contains("add-only pass")));
        let paused = messages
            .iter()
            .position(|m| m.contains("Campaign paused before starting"))
            .unwrap();
        assert!(
            !messages[paused + 1..]
                .iter()
                .any(|m| m.contains("fresh attempt budget"))
        );
    });
}

#[test]
fn off_the_revive_is_todays() {
    run_test(async {
        let life = build(ScopeGateMode::Off);
        life.write_gdd(APPROVED);
        let before = seeded(&life);

        assert!(life.revive().await);

        let campaign = life.rig.get(&before.id);
        assert!(campaign.requirements.is_none());
        assert!(campaign.milestones[0].evidence.judgement_basis.is_none());
        assert_eq!(campaign.delivery.delivery_revives, Some(2.0));
        assert_eq!(campaign.gdd_revision, None);
        assert_eq!(life.planner.calls.get(), 0);
    });
}

/// A running campaign whose ledger is built, LD-1 and LD-2 passing their system-written tests.
async fn amendable(mode: ScopeGateMode) -> (Life, String, Vec<RequirementRow>) {
    let life = build(mode);
    life.write_gdd(APPROVED);
    let seed = approved_and_running(&life);
    life.rig.save(&seed);
    // Built the way a settle builds it.
    let held = life.held(&seed.id);
    assert!(life.ensure_ledger(&held).await.changed);
    held.with(|c| {
        for row in &mut c.requirements.as_mut().unwrap().rows {
            let label = row.label.as_ref().map(lossy).unwrap_or_default();
            if label == "LD-1" || label == "LD-2" {
                row.status = RequirementStatus::Passing;
                row.last = Some(result("rev-a", 5.0));
                row.checks = vec![AcceptanceCheckRef::Test {
                    test_name: format!(
                        "Strada.Acceptance.M1.Acceptance_M1.{}",
                        label.replace('-', "")
                    ),
                    path: "Assets/StradaAcceptance/M1/Acceptance_M1.cs".into(),
                    body_sha: "b".repeat(64),
                    constructs: None,
                    superseded_at_ms: None,
                    weak: None,
                }];
            }
        }
    });
    life.persist(&held);
    let rows = rows_of(&life.rig.get(&seed.id)).to_vec();
    (life, seed.id, rows)
}

fn approved_and_running(life: &Life) -> Campaign {
    let mut seed = in_flight(life, &queued());
    seed.state = CampaignState::Executing;
    seed.gdd_sha256 = Some(sha256_of(&js(APPROVED)));
    seed.gdd_revision = Some(1.0);
    seed
}

fn lineage(row: &RequirementRow) -> Option<String> {
    decode_requirement(row.encoded.clone())
        .unwrap()
        .identity
        .map(|i| i.lineage)
}

#[test]
fn a_cosmetic_rewording_keeps_its_row_and_a_changed_number_reopens_it() {
    run_test(async {
        let (life, id, rows) = amendable(ScopeGateMode::Shadow).await;
        let ld1 = by_label(&rows, "LD-1");
        let ld2 = by_label(&rows, "LD-2");
        let ld3 = by_label(&rows, "LD-3");
        let amended = amended();
        life.write_gdd(&amended);

        assert_eq!(life.amend(&id), Some(sha256_of(&js(&amended))));

        let campaign = life.rig.get(&id);
        let ledger = campaign.requirements.clone().unwrap();
        assert_eq!(ledger.gdd_sha256, sha256_of(&js(&amended)));
        assert_eq!(ledger.gdd_revision, 2.0);
        let cosmetic = by_label(&ledger.rows, "LD-1");
        assert_eq!(
            lossy(&cosmetic.text),
            "LD-1: The player must TAP the lantern, to light the next buoy!"
        );
        assert_eq!(lineage(&cosmetic), lineage(&ld1));
        assert_eq!(cosmetic.status, RequirementStatus::Passing);
        assert_eq!(cosmetic.last, ld1.last);
        assert_eq!(cosmetic.checks, ld1.checks);
        assert_eq!(cosmetic.owner.as_deref(), Some("m1"));
        assert_eq!(cosmetic.gdd_revision, 2.0);

        let changed = by_label(&ledger.rows, "LD-2");
        assert_eq!(
            lossy(&changed.text),
            "LD-2: A buoy must stay lit for 11 seconds."
        );
        assert_eq!(lineage(&changed), lineage(&ld2));
        assert_ne!(changed.rid, ld2.rid);
        assert_eq!(changed.status, RequirementStatus::Open);
        assert_eq!(changed.last, None);
        assert!(matches!(
            changed.bounds,
            Some(RequirementBounds::Exact { value, .. }) if value == 11.0
        ));
        assert_eq!(changed.checks.len(), 1);
        let name_of = |check: &AcceptanceCheckRef| match check {
            AcceptanceCheckRef::Test { test_name, .. } => test_name.clone(),
            _ => String::new(),
        };
        assert_eq!(name_of(&changed.checks[0]), name_of(&ld2.checks[0]));
        assert!(matches!(
            changed.checks[0],
            AcceptanceCheckRef::Test { superseded_at_ms: Some(at), .. } if at > 0.0
        ));
        assert_eq!(changed.owner.as_deref(), Some("m1"));

        // Untouched wording: the same row.
        let same = by_label(&ledger.rows, "LD-3");
        assert_eq!(
            (same.rid, same.owner.as_deref(), same.gdd_revision),
            (ld3.rid, Some("m1"), 2.0)
        );
        assert_eq!(ids_of(&campaign, 0), owned(&ledger.rows, "m1"));

        // The add-only pass is owed for the new revision, and the next settle runs it once.
        assert_eq!(ledger.model_pass_revision, Some(1.0));
        let calls = life.planner.calls.get();
        let held = life.held(&id);
        assert!(life.ensure_ledger(&held).await.changed);
        assert!(life.planner.calls.get() > calls);
        assert_eq!(
            held.with(|c| c.requirements.as_ref().unwrap().model_pass_revision),
            Some(2.0)
        );
    });
}

#[test]
fn a_save_from_a_copy_read_before_the_amendment_does_not_put_the_old_rows_back() {
    run_test(async {
        let (life, id, _) = amendable(ScopeGateMode::Shadow).await;
        let stale = life.held(&id);
        let amended = amended();
        life.write_gdd(&amended);
        assert_eq!(life.amend(&id), Some(sha256_of(&js(&amended))));

        assert!(life.persist(&stale));

        let campaign = life.rig.get(&id);
        assert_eq!(campaign.gdd_revision, Some(2.0));
        assert_eq!(campaign.requirements.as_ref().unwrap().gdd_revision, 2.0);
        assert_eq!(
            lossy(&by_label(rows_of(&campaign), "LD-2").text),
            "LD-2: A buoy must stay lit for 11 seconds."
        );
        assert_eq!(ids_of(&campaign, 0), owned(rows_of(&campaign), "m1"));
    });
}

#[test]
fn a_save_from_a_copy_read_before_the_ledger_was_built_does_not_drop_it() {
    run_test(async {
        let life = build(ScopeGateMode::Shadow);
        life.write_gdd(APPROVED);
        let seed = approved_and_running(&life);
        life.rig.save(&seed);
        // A settle holds this copy across its awaits.
        let stale = life.held(&seed.id);
        let held = life.held(&seed.id);
        assert!(life.ensure_ledger(&held).await.changed);
        assert!(life.persist(&held));
        assert!(stale.with(|c| c.requirements.is_none()));

        assert!(life.persist(&stale));

        let kept = life.rig.get(&seed.id);
        let held = held.with(|c| c.campaign.clone());
        assert_eq!(kept.requirements, held.requirements);
        assert_eq!(ids_of(&kept, 0), ids_of(&held, 0));
        assert!(!ids_of(&kept, 0).is_empty());

        // A copy that drops the rows on purpose says so.
        let clearing = life.held(&seed.id);
        clearing.with(|c| c.requirements = None);
        assert!(life.manager.persist(&clearing, true).unwrap());
        assert!(life.rig.get(&seed.id).requirements.is_none());
    });
}

#[test]
fn off_an_amendment_changes_the_approved_document_and_nothing_else() {
    run_test(async {
        let (life, id, _) = amendable(ScopeGateMode::Shadow).await;
        let rows_before = life.rig.get(&id).requirements.clone();
        // The same store under a manager running with the gate off.
        let mut options = life.rig.options();
        options.scope_gate_mode = Some(ScopeGateMode::Off);
        let off = CampaignManager::new(options);
        let amended = amended();
        life.write_gdd(&amended);
        assert_eq!(
            off.amend_approved_gdd(&id).unwrap().map(|a| a.hash),
            Some(sha256_of(&js(&amended)))
        );
        assert_eq!(life.rig.get(&id).requirements, rows_before);
    });
}

/// The stored `requirements_json`, read and written on a second connection.
struct Raw {
    db: sb_sqlite::Db,
    handle: sb_sqlite::Handle,
}

impl Raw {
    fn open(rig: &Rig) -> Raw {
        let handle = rig
            .db
            .open(&format!("{}/campaigns.db", rig.dir.path()))
            .unwrap();
        Raw {
            db: rig.db.clone(),
            handle,
        }
    }

    fn set(&self, json: &str, id: &str) {
        let sql = format!("UPDATE campaigns SET requirements_json = '{json}' WHERE id = '{id}'");
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }

    fn get(&self, id: &str) -> Option<String> {
        let sql = format!("SELECT requirements_json AS r FROM campaigns WHERE id = '{id}'");
        let rows = self
            .db
            .with(&self.handle, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap();
        rows.into_iter()
            .next()
            .and_then(|row| row.get("r").and_then(|v| v.as_str()).map(lossy))
    }
}

#[test]
fn an_unreadable_stored_ledger_is_not_built_over_at_a_revive() {
    run_test(async {
        let life = build(ScopeGateMode::On);
        life.write_gdd(APPROVED);
        let seed = seeded(&life);
        let damaged = r#"{"version":1,"rows":[{"rid":"#;
        let raw = Raw::open(&life.rig);
        raw.set(damaged, &seed.id);
        assert_eq!(life.rig.get(&seed.id).requirements_unreadable, Some(true));

        assert!(life.revive().await);

        let campaign = life.rig.get(&seed.id);
        assert_eq!(campaign.state, CampaignState::Executing);
        assert!(campaign.requirements.is_none());
        assert_eq!(campaign.requirements_unreadable, Some(true));
        assert_eq!(raw.get(&seed.id).as_deref(), Some(damaged));
        assert!(
            campaign
                .milestones
                .iter()
                .all(|m| m.spec.requirement_ids.is_none())
        );
        // The gate does not start on rows it does not have.
        assert_eq!(campaign.scope_gate_since, None);
        assert_eq!(life.planner.calls.get(), 0);
    });
}

fn owners(id: &str, section: &str) -> OwnerCandidate {
    OwnerCandidate {
        id: id.into(),
        covered_sections: Some(vec![js(section)]),
        prompt: None,
    }
}

#[test]
fn a_replanned_ladder_owns_the_stored_rows_again() {
    run_test(async {
        let life = build(ScopeGateMode::Shadow);
        life.write_gdd(APPROVED);
        let mut seed = approved_and_running(&life);
        // The old ladder planned the rules second and left the screens out.
        let old = build_ledger(
            (&seed).into(),
            &[owners("m1", "Overview"), owners("m2", "Core Rules")],
            &LedgerReadOptions {
                at_ms: 1_000.0,
                max_rows: None,
                excluded: vec![js("Screens: after launch")],
            },
            &[],
        )
        .unwrap()
        .unwrap()
        .ledger;
        assert_eq!(by_label(&old.rows, "LD-1").owner.as_deref(), Some("m2"));
        assert_eq!(
            starting(&old.rows, "The harbour menu must show")
                .unwrap()
                .status,
            RequirementStatus::Excluded
        );
        seed.state = CampaignState::Failed;
        seed.milestones = Vec::new();
        seed.current_milestone = 0.0;
        seed.requirements = Some(old);
        life.rig.save(&seed);

        assert!(life.revive().await);
        life.submitted_once().await;

        let campaign = life.rig.get(&seed.id);
        let rows = rows_of(&campaign);
        assert_eq!(by_label(rows, "LD-1").owner.as_deref(), Some("m1"));
        assert_eq!(
            by_label(rows, "LD-1")
                .ownership
                .iter()
                .map(|o| o.milestone_id.clone())
                .collect::<Vec<_>>(),
            ["m2", "m1"]
        );
        let harbour = starting(rows, "The harbour menu must show").unwrap();
        assert_eq!(harbour.status, RequirementStatus::Open);
        assert_eq!(harbour.owner.as_deref(), Some("m2"));
        assert_eq!(harbour.excluded_because, None);
        assert_eq!(ids_of(&campaign, 0), owned(rows, "m1"));
    });
}

#[test]
fn a_ledger_that_could_not_be_read_is_said_in_the_chat() {
    run_test(async {
        let planned = build(ScopeGateMode::Shadow);
        READ_FAULT.set(Some("invented reader fault"));
        planned.start();
        planned.submitted_once().await;
        planned.told_of("Milestone ladder ready").await;
        let announcement = planned.message(|m| m.contains("Milestone ladder ready"));
        assert!(matches(
            &announcement,
            "GDD rows could not be read.*invented reader fault",
            ""
        ));
        // Only a retry that happens is promised: no settle reads the rows.
        assert!(announcement.contains("the next revive reads them again"));
        assert!(!announcement.contains("settle"));

        let revived = build(ScopeGateMode::Shadow);
        revived.write_gdd(APPROVED);
        seeded(&revived);
        assert!(revived.revive().await);
        READ_FAULT.set(None);
        let revive = revived.message(|m| m.starts_with("Reviving the campaign"));
        assert!(matches(
            &revive,
            "GDD rows could not be read.*invented reader fault",
            ""
        ));
        assert!(!revive.contains("settle"));
    });
}

#[test]
fn an_add_only_pass_that_fails_after_a_revives_submit_is_named() {
    run_test(async {
        let passed = build(ScopeGateMode::Shadow);
        passed.write_gdd(APPROVED);
        let seed = seeded(&passed);
        PASS_FAULT.set(Some("invented pass fault"));
        assert!(passed.revive().await);
        assert_eq!(passed.tasks.submitted(), 1);
        let failed = passed.message(|m| m.contains("invented pass fault"));
        // The rows were read; the pass over them is what failed.
        assert!(matches(
            &failed,
            "add-only pass over the GDD could not run.*invented pass fault",
            ""
        ));
        assert!(!failed.contains("could not be read"));
        assert!(failed.contains("the next revive that starts a sprint asks the model again"));
        assert!(!failed.contains("settle"));
        assert!(!rows_of(&passed.rig.get(&seed.id)).is_empty());

        // The promise holds: the next revive runs the pass.
        PASS_FAULT.set(None);
        passed
            .rig
            .change(&seed.id, |c| c.state = CampaignState::Failed);
        assert!(passed.revive().await);
        assert!(passed.planner.calls.get() > 0);
        assert_eq!(
            passed
                .rig
                .get(&seed.id)
                .requirements
                .as_ref()
                .unwrap()
                .model_pass_revision,
            Some(1.0)
        );

        // At plan time too: the rows read are announced, and the pass is named.
        let planned = build(ScopeGateMode::Shadow);
        PASS_FAULT.set(Some("invented pass fault"));
        let id = planned.start();
        planned.submitted_once().await;
        planned.told_of("Milestone ladder ready").await;
        PASS_FAULT.set(None);
        let announcement = planned.message(|m| m.contains("Milestone ladder ready"));
        assert!(matches(
            &announcement,
            r"row\(s\) read from the approved GDD",
            ""
        ));
        assert!(matches(
            &announcement,
            "add-only pass over the GDD could not run.*invented pass fault",
            ""
        ));
        assert!(!announcement.contains("could not be read"));
        assert_eq!(
            planned
                .rig
                .get(&id)
                .requirements
                .as_ref()
                .unwrap()
                .model_pass_revision,
            None
        );
    });
}

#[test]
fn a_pass_whose_every_call_failed_and_an_amendment_promise_the_model_only_at_a_revive() {
    run_test(async {
        let ask: Ask = Rc::new(|| Box::pin(async { Err(Error::new("invented model outage")) }));
        let life = build_with(ScopeGateMode::Shadow, ask, None);
        life.write_gdd(APPROVED);
        seeded(&life);
        assert!(life.revive().await);
        let owed = life.message(|m| m.contains("could not run"));
        assert!(matches(
            &owed,
            r"add-only pass over the GDD could not run \(\d+ call\(s\) failed\)",
            ""
        ));
        assert!(owed.contains("the next revive that starts a sprint asks the model again"));
        assert!(!owed.contains("settle"));

        life.write_gdd(&amended());
        let handled = life
            .manager
            .try_handle_amendment("chat-1", &js("amend gdd"), Some("owner-1"))
            .await
            .unwrap();
        assert!(handled);
        let amended = life.message(|m| m.starts_with("GDD amendment acknowledged"));
        assert!(amended.contains("The add-only pass is owed for the amended document: the next revive that starts a sprint asks the model again."));
        assert!(!amended.contains("settle"));
    });
}

#[test]
fn the_add_only_pass_asks_about_no_text_but_the_one_the_ledger_was_read_from() {
    run_test(async {
        let life = build(ScopeGateMode::Shadow);
        life.write_gdd(APPROVED);
        let seed = approved_and_running(&life);
        life.rig.save(&seed);
        let mut held = life.rig.get(&seed.id);
        // The rows are read and the model pass is still owed for revision 1…
        held.requirements = Some(
            build_ledger(
                (&held.campaign).into(),
                &[owners("m1", "Core Rules"), owners("m2", "Screens")],
                &LedgerReadOptions {
                    at_ms: 1_000.0,
                    max_rows: None,
                    excluded: Vec::new(),
                },
                &[],
            )
            .unwrap()
            .unwrap()
            .ledger,
        );
        // …but the text the campaign now carries is not the one those rows came from.
        held.gdd_text = Some(js(&amended()));
        let held = CampaignCell::new(held);

        let result = life.ensure_ledger(&held).await;

        assert!(!result.changed);
        assert_eq!(life.planner.calls.get(), 0);
        held.with(|c| {
            let ledger = c.requirements.as_ref().unwrap();
            assert_eq!(ledger.model_pass_revision, None);
            assert!(
                !ledger
                    .rows
                    .iter()
                    .any(|r| r.source == RequirementSource::LlmAdded)
            );
        });
    });
}
