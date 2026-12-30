//! Part 3 of the manager against the recorded answers of the original
//! (rust/fixtures/sb-campaign/W9-CAM4/record.ts).

#![allow(clippy::unwrap_used)]

use super::gdd_repository::sha256_of;
use super::ledger_pass::LedgerRead;
use super::planning::CampaignPlanning;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};
use sb_acceptance::campaign::types::PlannedLadder;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::producer_evidence::{
    EvidenceDecision, EvidenceRefusal, RequestedSessions, parse_producer_evidence,
};
use sb_acceptance::campaign::requirement_ledger::LedgerReadOptions;
use sb_acceptance::campaign::review_findings::ReviewGateOutcome;
use sb_acceptance::campaign::scope_settle::ScopeDeliveryProofs;
use sb_acceptance::campaign::scope_types::{
    AcceptanceAuthorLike, AcceptanceCheckBody, AcceptanceCompileError, AcceptanceSource,
    AcceptanceSuiteRunner, AcceptanceWriteContext, AcceptanceWriteResult, AcceptanceWriter,
    GateOutcome, Gates, Judgement, RequirementRow, SuiteAnswer, WriterIndependence,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::tasks::test_verdict::parse_run_integrity;
use sb_replay::{Case, Outcome, TempDir, object};
use sb_sqlite::{Db, Handle};

use super::fingerprint::HASHED;
use super::manager::{BuildPlayer, CampaignManager, CampaignManagerOptions, RunAnswer, RunPlayer};
use super::part3_calls::{Part3Others, TicketBinding, TreeForClosure, set_part3_others};
use super::parts::{OtherParts, SettleWork};
use super::repo::RepoState;
use super::scope_gate::ScopeContext;
use super::scope_measure::Applied;
use super::scope_service::CompileVerdict;
use super::stubs_cam4::LedgerOutcome;
use super::stubs_cam5::{Amended, NamedGdd};
use super::tests_manager::{Fake, World, set_task};
use super::{CampaignCell, CampaignMessenger};
use crate::Error;

const T0: f64 = 1_800_000_000_000.0;

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null))
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).and_then(Value::as_str).cloned()
}

fn string(value: &Value) -> String {
    value
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn flag(value: &Value, key: &str) -> bool {
    get(value, key).and_then(Value::as_bool) == Some(true)
}

fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(string)
        .collect()
}

/// What the case tells the stand-ins to do, and what they were asked.
#[derive(Default)]
struct Script {
    log: RefCell<Vec<Value>>,
    builds: RefCell<Value>,
    runs: RefCell<VecDeque<Value>>,
    suite: RefCell<Value>,
    review: RefCell<Value>,
    prose: RefCell<bool>,
    tickets: RefCell<usize>,
    decisions: RefCell<VecDeque<Value>>,
    flaked: RefCell<usize>,
}

impl Script {
    fn log<const N: usize>(&self, entry: [Value; N]) {
        self.log.borrow_mut().push(Value::Array(entry.into()));
    }

    fn set(&self, patch: &Value, world: &World) {
        for (key, value) in patch.as_object().unwrap().iter() {
            match key.to_string_lossy().as_str() {
                "builds" => *self.builds.borrow_mut() = value.clone(),
                "runs" => {
                    *self.runs.borrow_mut() = value.as_array().unwrap().iter().cloned().collect();
                }
                "decisions" => {
                    *self.decisions.borrow_mut() =
                        value.as_array().unwrap().iter().cloned().collect();
                }
                "suite" => *self.suite.borrow_mut() = value.clone(),
                "review" => *self.review.borrow_mut() = value.clone(),
                "prose" => *self.prose.borrow_mut() = value.as_bool() == Some(true),
                "tasks" => {
                    for (id, task) in value.as_object().unwrap().iter() {
                        let id = id.to_string_lossy();
                        set_task(world, &id, task);
                        let created = get(task, "createdAt").and_then(Value::as_number);
                        let mut tasks = world.tasks.borrow_mut();
                        let held = tasks.iter_mut().find(|t| t.id == id).unwrap();
                        held.created_at = created.unwrap_or(held.created_at);
                        if let Some(raw) =
                            get(task, "verification").and_then(|v| get(v, "runIntegrity"))
                        {
                            held.verification = Some(TaskTestVerdict {
                                run_integrity: parse_run_integrity(raw),
                                ..Default::default()
                            });
                        }
                    }
                }
                other => panic!("unknown script key {other}"),
            }
        }
    }
}

#[async_trait::async_trait(?Send)]
impl OtherParts for Script {
    fn submit_current_milestone(
        &self,
        campaign: &CampaignCell,
        count_attempt: Option<bool>,
    ) -> Result<(), Error> {
        self.log([
            "part".into(),
            "submit".into(),
            campaign.with(|c| c.current_milestone).into(),
            or_null(count_attempt),
        ]);
        Ok(())
    }

    async fn on_milestone_outcome(
        &self,
        _campaign: &CampaignCell,
        milestone_id: &str,
        status: TaskStatus,
        output: &JsString,
        count_attempt: bool,
    ) -> Result<(), Error> {
        self.log([
            "part".into(),
            "outcome".into(),
            milestone_id.into(),
            status.as_str().into(),
            output.clone().into(),
            count_attempt.into(),
        ]);
        Ok(())
    }

    fn enqueue_settle(&self, _campaign_id: &str, _work: SettleWork) {
        panic!("not reached by these cases")
    }
    async fn handle_task_settled(
        &self,
        _task_id: &str,
        _status: TaskStatus,
        _output: &JsString,
    ) -> Result<(), Error> {
        panic!("not reached by these cases")
    }
    async fn on_draft_settled(
        &self,
        _campaign: &CampaignCell,
        _status: TaskStatus,
        _output: &JsString,
    ) -> Result<(), Error> {
        panic!("not reached by these cases")
    }
    async fn project_revision(&self) -> Result<String, Error> {
        panic!("not reached by these cases")
    }
    async fn ensure_ledger(&self, _campaign: &CampaignCell) -> Result<LedgerOutcome, Error> {
        panic!("not reached by these cases")
    }
    fn ensure_ledger_read(&self, _campaign: &CampaignCell) -> Result<LedgerOutcome, Error> {
        panic!("not reached by these cases")
    }
    async fn complete_ledger_pass_after_submit(&self, _campaign_id: &str) -> Result<(), Error> {
        panic!("not reached by these cases")
    }
    fn ledger_options(&self, _campaign: &CampaignCell) -> Result<LedgerReadOptions, Error> {
        panic!("not reached by these cases")
    }
    fn amend_approved_gdd(&self, _campaign_id: &str) -> Result<Option<Amended>, Error> {
        panic!("not reached by these cases")
    }
    async fn gather_independent_review(&self, _campaign: &CampaignCell) -> Result<(), Error> {
        panic!("not reached by these cases")
    }
    fn build_delivery_report(
        &self,
        _campaign: &CampaignCell,
        _negative_controls: bool,
    ) -> Result<JsString, Error> {
        panic!("not reached by these cases")
    }
    fn find_newest_gdd_path(&self, _written_since: Option<f64>) -> Result<Option<String>, Error> {
        panic!("not reached by these cases")
    }
    fn read_named_gdd(&self, _named: &str) -> Result<NamedGdd, Error> {
        panic!("not reached by these cases")
    }
    fn persist_supplied_gdd(
        &self,
        _gdd_text: &JsString,
        _source_name: &str,
        _held: Option<bool>,
    ) -> Result<Option<String>, Error> {
        panic!("not reached by these cases")
    }
    fn record_campaign_history(&self, _campaign: &CampaignCell) -> Result<(), Error> {
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl Part3Others for Script {
    fn gdd_text_of(&self, campaign: Option<&CampaignCell>) -> Result<Option<JsString>, Error> {
        Ok(campaign.and_then(|c| c.with(|c| c.gdd_text.clone())))
    }

    async fn tree_for_closure(&self) -> TreeForClosure {
        TreeForClosure {
            revision: "rev1".into(),
            dirty: false,
            tracked: true,
            unknown: false,
            for_closure: "rev1".into(),
        }
    }

    fn changed_only_prose(
        &self,
        _milestone: &sb_acceptance::campaign::model::CampaignMilestone,
    ) -> bool {
        *self.prose.borrow()
    }

    fn ticket(
        &self,
        _milestone_id: Option<&str>,
        binding: &TicketBinding,
    ) -> (String, Option<EvidenceDecision>) {
        let sessions = match &binding.requested_sessions {
            None => Value::Null,
            Some(RequestedSessions::All) => "all".into(),
            Some(RequestedSessions::List(all)) => {
                Value::Array(all.iter().map(|n| (*n).into()).collect())
            }
        };
        self.log([
            "ticket".into(),
            binding.kind.as_str().into(),
            binding.medium.as_str().into(),
            or_null(binding.target.clone()),
            or_null(binding.artifact_path.clone()),
            sessions,
        ]);
        *self.tickets.borrow_mut() += 1;
        let decision = self
            .decisions
            .borrow_mut()
            .pop_front()
            .map(|d| decision_of(&d));
        (format!("run-{}", self.tickets.borrow()), decision)
    }

    async fn gather_independent_review(
        &self,
        _campaign: &CampaignCell,
    ) -> Result<ReviewGateOutcome, Error> {
        let review = self.review.borrow();
        let list = |key: &str| get(&review, key).map(strings).unwrap_or_default();
        Ok(ReviewGateOutcome {
            reopened: list("reopened"),
            added: list("added"),
            disclosed: list("disclosed")
                .iter()
                .map(|s| s.as_str().into())
                .collect(),
            changed: get(&review, "changed")
                .and_then(Value::as_number)
                .unwrap_or(0.0) as usize,
        })
    }
}

fn decision_of(value: &Value) -> EvidenceDecision {
    match get(value, "receipt").and_then(Value::as_str) {
        Some(receipt) => EvidenceDecision::Admitted {
            record_sha256: String::new(),
            record: Box::new(parse_producer_evidence(Some(receipt)).unwrap()),
        },
        None => EvidenceDecision::Refused {
            refusal: EvidenceRefusal::parse(&string(get(value, "refusal").unwrap())).unwrap(),
            detail: text(value, "detail").unwrap(),
        },
    }
}

struct Author(Rc<Script>);

impl Author {
    fn answer(rows: &[RequirementRow]) -> Result<AcceptanceWriteResult, AppError> {
        let body = |row: &RequirementRow| {
            let label = row.label.clone().unwrap_or_default().to_string_lossy();
            AcceptanceCheckBody {
                rid: row.rid.clone(),
                setup: None,
                act: None,
                observe: Some(format!("Probe.Value(\"{label}\")").as_str().into()),
                body: Some(
                    format!("Assert.IsTrue(Probe.Flag(\"{label}\"));")
                        .as_str()
                        .into(),
                ),
            }
        };
        Ok(AcceptanceWriteResult {
            checks: rows.iter().map(body).collect(),
            writer: Some(AcceptanceWriter {
                provider: "p".into(),
                model: "writer-1".into(),
                independence: WriterIndependence::DifferentModel,
            }),
            ..AcceptanceWriteResult::default()
        })
    }

    fn said<const N: usize>(&self, what: &str, rest: [Value; N]) {
        let mut entry: Vec<Value> = vec!["author".into(), what.into()];
        entry.extend(rest);
        self.0.log.borrow_mut().push(Value::Array(entry));
    }
}

#[async_trait::async_trait(?Send)]
impl AcceptanceAuthorLike for Author {
    async fn write(
        &self,
        rows: &[RequirementRow],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        let labels = rows
            .iter()
            .map(|r| r.label.clone().unwrap_or_default().into())
            .collect();
        self.said("write", [Value::Array(labels)]);
        Self::answer(rows)
    }
    async fn regenerate(
        &self,
        row: &RequirementRow,
        problems: &[JsString],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        let problems = problems.iter().map(|p| p.clone().into()).collect();
        self.said(
            "regenerate",
            [
                row.label.clone().unwrap_or_default().into(),
                Value::Array(problems),
            ],
        );
        Self::answer(std::slice::from_ref(row))
    }
    async fn repair_compile(
        &self,
        file: &AcceptanceSource,
        errors: &[AcceptanceCompileError],
        ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.said(
            "repairCompile",
            [file.path.as_str().into(), (errors.len() as f64).into()],
        );
        Self::answer(ctx.rows.as_deref().unwrap_or_default())
    }
    async fn rebind(
        &self,
        row: &RequirementRow,
        _body: &JsString,
        _surface: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.said("rebind", [row.label.clone().unwrap_or_default().into()]);
        Self::answer(std::slice::from_ref(row))
    }
    async fn revise(
        &self,
        row: &RequirementRow,
        _body: &JsString,
        reason: &JsString,
        _failure_message: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        self.said(
            "revise",
            [
                row.label.clone().unwrap_or_default().into(),
                reason.clone().into(),
            ],
        );
        Self::answer(std::slice::from_ref(row))
    }
    fn describe(&self) -> String {
        "writer-1".into()
    }
}

/// A file of the project, its stamp the pinned clock's.
fn write(project: &str, rel: &str, content: &str) -> Result<(), String> {
    let at = Path::new(project).join(rel);
    std::fs::create_dir_all(at.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&at, content).map_err(|e| e.to_string())?;
    let file = std::fs::File::options()
        .write(true)
        .open(&at)
        .map_err(|e| e.to_string())?;
    let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_millis(T0 as u64);
    file.set_modified(stamp).map_err(|e| e.to_string())
}

fn git(project: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(project)
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
}

struct Side {
    db: Db,
    handle: Handle,
}

impl Side {
    fn all(&self, sql: &'static str) -> Vec<Value> {
        self.db
            .with(&self.handle, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap()
            .into_iter()
            .map(Value::Object)
            .collect()
    }

    fn insert(&self, row: &Object) {
        let columns: Vec<String> = row.iter().map(|(k, _)| k.to_string_lossy()).collect();
        let marks = vec!["?"; columns.len()].join(",");
        let sql = format!(
            "INSERT INTO campaigns ({}) VALUES ({marks})",
            columns.join(",")
        );
        let values: Vec<Value> = row.iter().map(|(_, v)| v.clone()).collect();
        self.db
            .with(&self.handle, move |c| sb_sqlite::run(c, &sql, &values))
            .unwrap();
    }
}

fn ledger_answer(outcome: LedgerOutcome) -> Value {
    let mut out = Object::new();
    out.insert("changed", Value::from(outcome.changed));
    if let Some(note) = outcome.note {
        out.insert("note", Value::from(note));
    }
    Value::Object(out)
}

/// `readLedger`'s answer as the original returns it.
fn read_answer(read: &LedgerRead) -> Value {
    let mut out = Object::new();
    out.insert("changed", Value::from(read.changed));
    if let Some((adopted, legacy)) = &read.built {
        let legacy = legacy.iter().map(|id| id.as_str().into()).collect();
        let built = [
            ("adopted", Value::from(*adopted as f64)),
            ("legacy", Value::Array(legacy)),
        ];
        out.insert("built", object(built));
    }
    Value::Object(out)
}

struct Planner {
    answer: Option<String>,
    script: Rc<Script>,
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Planner {
    async fn plan_milestones(
        &self,
        _gdd_text: &JsString,
        _gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        _scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        Err(Error::new("not scripted"))
    }

    fn has_complete(&self) -> bool {
        self.answer.is_some()
    }

    async fn complete(&self, _system: &str, user: &JsString) -> Result<JsString, Error> {
        let sent = sha256_of(user);
        self.script.log(["complete".into(), sent[..12].into()]);
        match self.answer.as_deref() {
            Some("throw") | None => Err(Error::new("model down")),
            Some(answer) => Ok(JsString::from(answer)),
        }
    }

    async fn resolve_coverage_gaps(
        &self,
        _gdd_text: &JsString,
        _requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        Err(Error::new("not scripted"))
    }

    async fn audit_coverage(
        &self,
        _gdd_text: &JsString,
        _milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        Err(Error::new("not scripted"))
    }
}

/// Every file under `dir`, as `[path, content]`, in name order.
fn listed(g: &Ground, dir: &std::path::Path, out: &mut Vec<Value>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.map(|e| e.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            listed(g, &path, out);
        } else {
            let content = std::fs::read_to_string(&path).unwrap();
            let pair = [path.to_str().unwrap().into(), content.into()];
            out.push(g.mask(&Value::Array(pair.into())));
        }
    }
}

struct Ground {
    _root: TempDir,
    project: String,
    side: Side,
    storage: Rc<CampaignStorage>,
    script: Rc<Script>,
    manager: Rc<CampaignManager>,
    row: Object,
    cell: CampaignCell,
}

fn replace(value: &Value, from: &str, to: &str) -> Value {
    let text = sb_js::json::stringify(value).unwrap();
    sb_js::json::parse(&text.replace(from, to)).unwrap()
}

impl Ground {
    fn mask(&self, value: &Value) -> Value {
        replace(value, &self.project, "<project>")
    }

    fn row_now(&self) -> Value {
        let rows = self.side.all("SELECT * FROM campaigns WHERE id = 'c1'");
        self.mask(rows.first().unwrap())
    }

    /// The stored row, after the campaign in hand is saved over it.
    fn stored(&self) -> Value {
        self.manager.persist(&self.cell, false).unwrap();
        self.row_now()
    }

    /// A build verdict as the store reads one.
    fn build_of(&self, value: &Value) -> PlayerBuildEvidence {
        let mut row = self.row.clone();
        row.insert("id", Value::from("tmp"));
        let milestone = object([
            ("id", "x".into()),
            ("title", "".into()),
            ("prompt", "".into()),
            ("status", "pending".into()),
            ("attempts", 0.0.into()),
            ("buildVerdict", value.clone()),
        ]);
        let ladder = sb_js::json::stringify(&Value::Array(vec![milestone])).unwrap();
        row.insert("milestones_json", Value::from(ladder.as_str()));
        self.side.insert(&row);
        let held = self.storage.get("tmp").unwrap().unwrap();
        let built = held.milestones[0].evidence.build_verdict.clone().unwrap();
        self.side
            .db
            .with(&self.side.handle, |c| {
                sb_sqlite::exec(c, "DELETE FROM campaigns WHERE id = 'tmp'")
            })
            .unwrap();
        built
    }
}

fn ground(input: &Value, world: Rc<World>) -> Ground {
    let setup = input.get("setup").unwrap();
    let root = TempDir::new().unwrap();
    let real = root.path();
    let project = format!("{real}/project");
    std::fs::create_dir_all(&project).unwrap();
    for file in get(setup, "files")
        .and_then(Value::as_array)
        .unwrap_or_default()
    {
        let file = strings(file);
        write(&project, &file[0], &file[1]).unwrap();
    }
    if flag(setup, "git") {
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Recorder"],
            &["config", "user.email", "recorder@example.invalid"],
            &["config", "commit.gpgsign", "false"],
            &["add", "-A"],
            &["commit", "-q", "--allow-empty", "-m", "baseline"],
        ] {
            git(&project, args).unwrap();
        }
    }
    let script = Rc::new(Script {
        suite: RefCell::new(Value::Object(Object::new())),
        ..Script::default()
    });
    let db = Db::spawn().unwrap();
    let db_path = format!("{real}/campaigns.db");
    let storage = Rc::new(
        CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap(),
    );
    let side = Side {
        handle: db.open(&db_path).unwrap(),
        db: db.clone(),
    };
    let row = replace(input.get("row").unwrap(), "<project>", &project)
        .as_object()
        .unwrap()
        .clone();
    side.insert(&row);
    let log = script.clone();
    let messenger: CampaignMessenger = Rc::new(move |_chat, markdown| {
        log.log(["tell".into(), markdown.into()]);
        Box::pin(async { Ok(()) })
    });
    let env = [("TZ".to_owned(), "UTC".to_owned())].into_iter().collect();
    let gate = get(setup, "gate")
        .map(string)
        .unwrap_or_else(|| "on".into());
    let state = Rc::new(std::cell::Cell::new(7_u32));
    let manager = CampaignManager::new(CampaignManagerOptions {
        storage: storage.clone(),
        planner: Rc::new(Planner {
            answer: get(setup, "planner").map(string),
            script: script.clone(),
        }),
        task_manager: Rc::new(Fake(world.clone())),
        messenger,
        project_root: project.clone(),
        approval_timeout_ms: None,
        health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        env,
        db,
        random: Rc::new(move || super::tests_manager::mulberry32(&state)),
        implementation_revive_delay_ms: None,
        vision_provider: None,
        verify_compile: None,
        receipts_expected: get(setup, "receipts").and_then(Value::as_bool),
        build_player: flag(setup, "builder").then(|| builder(&script)),
        run_playmode_suite: None,
        delivery_resume_delay_ms: None,
        run_player: flag(setup, "player").then(|| player(&script, &project)),
        device_installer: None,
        attach: None,
        independent_reviewer: None,
        max_milestone_attempts: None,
        max_draft_attempts: None,
        retry_adoption_grace_ms: None,
        completed_settle_delay_ms: None,
        milestone_time_box_ms: None,
        project_lock_timeout_ms: input
            .get("setup")
            .and_then(|s| get(s, "lockTimeoutMs"))
            .and_then(Value::as_number),
        style_analysis: None,
        acceptance_author: flag(setup, "author").then(|| Rc::new(Author(script.clone())) as _),
        run_acceptance_suite: flag(setup, "runner").then(|| suite(&script, &project)),
        scope_gate_mode: [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On]
            .into_iter()
            .find(|m| m.as_str() == gate),
        max_requirement_rows: None,
    });
    manager.set_other_parts(script.clone());
    set_part3_others(Some(script.clone()));
    let cell = CampaignCell::new(storage.get("c1").unwrap().unwrap());
    Ground {
        _root: root,
        project,
        side,
        storage,
        script,
        manager,
        row,
        cell,
    }
}

fn builder(script: &Rc<Script>) -> BuildPlayer {
    let script = script.clone();
    Rc::new(move |_root, target, run_id| {
        let script = script.clone();
        Box::pin(async move {
            script.log(["build".into(), or_null(target.clone()), or_null(run_id)]);
            let builds = script.builds.borrow();
            let answer = get(&builds, target.as_deref().unwrap_or("any")).cloned();
            drop(builds);
            if let Some(thrown) = answer.as_ref().and_then(|a| get(a, "throws")) {
                return Err(AppError::new(string(thrown)));
            }
            let answer = answer
                .unwrap_or_else(|| object([("ran", false.into()), ("detail", "no module".into())]));
            Ok(BUILDS.with(|b| b.borrow().as_ref().unwrap()(&answer)))
        })
    })
}

type DecodeBuild = Box<dyn Fn(&Value) -> PlayerBuildEvidence>;

thread_local! {
    /// The case's store, as the builder reads an answer through it.
    static BUILDS: RefCell<Option<DecodeBuild>> = const { RefCell::new(None) };
}

fn player(script: &Rc<Script>, project: &str) -> RunPlayer {
    let (script, project) = (script.clone(), project.to_owned());
    Rc::new(move |_root, artifact, spec, dispatch| {
        let (script, project) = (script.clone(), project.clone());
        Box::pin(async move {
            script.log([
                "play".into(),
                artifact.into(),
                spec.as_ref().map_or(Value::Null, spec_value),
                or_null(dispatch.as_ref().map(|d| d.run_id.clone())),
                or_null(dispatch.and_then(|d| d.target)),
            ]);
            let run = script.runs.borrow_mut().pop_front().unwrap_or(Value::Null);
            if let Some(verdict) = get(&run, "verdict") {
                let body = match verdict.as_str() {
                    Some(raw) => raw.to_string_lossy(),
                    None => sb_js::json::stringify(verdict).unwrap(),
                };
                let rel = "Recordings/player-playthrough/playthrough-verdict.json";
                write(&project, rel, &body).map_err(AppError::new)?;
            }
            if let Some(thrown) = get(&run, "throws") {
                return Err(AppError::new(string(thrown)));
            }
            Ok(text(&run, "receipt").map(|receipt| RunAnswer {
                receipt: Some(receipt),
                detail: None,
            }))
        })
    })
}

fn suite(script: &Rc<Script>, project: &str) -> AcceptanceSuiteRunner {
    let (script, project) = (script.clone(), project.to_owned());
    Rc::new(move |_root, run_id, filter| -> LocalFuture<'static, _> {
        let (script, project) = (script.clone(), project.clone());
        Box::pin(async move {
            let filter_text = filter.test_filter.clone().unwrap_or_default();
            let names: Vec<String> = filter_text
                .split(';')
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .collect();
            let listed = names.iter().map(|n| n.as_str().into()).collect();
            script.log(["suite".into(), run_id.as_str().into(), Value::Array(listed)]);
            let answer = script.suite.borrow().clone();
            if let Some(thrown) = get(&answer, "throws") {
                return Err(AppError::new(string(thrown)));
            }
            let outcome = |name: &str| {
                let tail = name.rsplit('.').next().unwrap_or_default();
                let key: String = tail.chars().take(4).collect();
                get(&answer, "outcomes")
                    .and_then(|o| get(o, &key))
                    .map_or_else(|| "pass".to_owned(), string)
            };
            let mut failed = Vec::new();
            for name in &names {
                let flaked = outcome(name) == "flaky" && {
                    *script.flaked.borrow_mut() += 1;
                    *script.flaked.borrow() == 1
                };
                if outcome(name) == "fail" || flaked {
                    failed.push(name.clone());
                }
            }
            let skipped = names.iter().filter(|n| outcome(n) == "skip").count();
            if !flag(&answer, "noRecord") {
                let total = names.len() - skipped;
                let record = object([
                    (
                        "runId",
                        if flag(&answer, "foreign") {
                            "someone-else".into()
                        } else {
                            run_id.as_str().into()
                        },
                    ),
                    ("measuredAt", "2027-01-15T08:00:00.000Z".into()),
                    ("total", (total as f64).into()),
                    ("passed", ((total - failed.len()) as f64).into()),
                    ("failed", (failed.len() as f64).into()),
                    ("skipped", 0.0.into()),
                    (
                        "failedNames",
                        Value::Array(failed.iter().map(|n| n.as_str().into()).collect()),
                    ),
                    ("unfiltered", false.into()),
                    ("filter", filter_text.as_str().into()),
                ]);
                let body = sb_js::json::stringify(&record).unwrap();
                write(&project, "Recordings/tests/playmode-last.json", &body)
                    .map_err(AppError::new)?;
            }
            let message = get(&answer, "message")
                .map_or_else(|| "Expected: 10\n    But was: 12".to_owned(), string);
            let content = get(&answer, "content").map_or_else(
                || {
                    if failed.is_empty() {
                        return "All tests passed".to_owned();
                    }
                    let listed: Vec<String> = failed
                        .iter()
                        .map(|n| format!("  {n}\n    {message}"))
                        .collect();
                    format!("Failed:\n{}\n", listed.join("\n"))
                },
                string,
            );
            Ok(SuiteAnswer {
                content: Some(content.as_str().into()),
                ..SuiteAnswer::default()
            })
        })
    })
}

fn spec_value(spec: &sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec) -> Value {
    let mut out = Object::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            out.insert(key, value);
        }
    };
    put("outcomeRequired", spec.outcome_required.map(Value::from));
    put("deadlineSeconds", spec.deadline_seconds.map(Value::from));
    put(
        "bootDeadlineSeconds",
        spec.boot_deadline_seconds.map(Value::from),
    );
    put("maxActions", spec.max_actions.map(Value::from));
    put("sessions", spec.sessions.clone().map(Value::from));
    put("trimmed", spec.trimmed.clone().map(Value::from));
    put("unfit", spec.unfit.clone().map(Value::from));
    Value::Object(out)
}

/// Each stamp's ctime is the machine's.
fn mask_ctime(line: &str) -> String {
    let (head, digest) = match line.find(":bytes=") {
        Some(at) => line.split_at(at),
        None => (line.strip_suffix('\n').unwrap(), "\n"),
    };
    if line.contains(":link:") {
        return line.to_owned();
    }
    let stamps = head.rsplit_once(':').unwrap().0;
    format!("{stamps}:<ctime>{digest}")
}

fn hex_run(c: char) -> bool {
    c.is_ascii_digit() || ('a'..='f').contains(&c)
}

/// `note.replace(/\b[0-9a-f]{7,40}\b/g, "<sha>")`.
fn mask_shas(note: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in note.chars().chain(['\0']) {
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
            continue;
        }
        if (7..=40).contains(&sb_js::len16(&word)) && word.chars().all(hex_run) {
            out.push_str("<sha>");
        } else {
            out.push_str(&word);
        }
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

fn gates_of(value: &Value) -> Gates {
    let gate = |key: &str| {
        get(value, key).map(|outcome| match string(outcome).as_str() {
            "pass" => GateOutcome::Pass,
            "fail" => GateOutcome::Fail,
            _ => GateOutcome::NotArmed,
        })
    };
    Gates {
        visual_evidence: gate("visualEvidence"),
        no_work: gate("noWork"),
        art: gate("art"),
        pros_only: gate("prosOnly"),
    }
}

fn proofs_value(proofs: ScopeDeliveryProofs) -> Value {
    let listed = proofs.proofs.into_iter().map(Value::from).collect();
    object([
        ("proofs", Value::Array(listed)),
        ("rowsFailing", proofs.rows_failing.into()),
        ("checksFaulted", proofs.checks_faulted.into()),
        ("unmeasured", proofs.unmeasured.into()),
    ])
}

async fn step(g: &Ground, world: &World, op: &str, args: &[Value]) -> Result<Value, Error> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let m = &g.manager;
    let cell = &g.cell;
    let inside = |rel: &str| format!("{}/{rel}", g.project);
    Ok(match op {
        "file" => {
            write(&g.project, &string(&arg(0)), &string(&arg(1))).map_err(AppError::new)?;
            Value::Null
        }
        "remove" => {
            let at = inside(&string(&arg(0)));
            let _ = std::fs::remove_dir_all(&at);
            let _ = std::fs::remove_file(&at);
            Value::Null
        }
        "link" => {
            let at = inside(&string(&arg(0)));
            std::fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(string(&arg(1)), at).unwrap();
            Value::Null
        }
        "script" => {
            g.script.set(&arg(0), world);
            Value::Null
        }
        "git" => {
            let all: Vec<String> = args.iter().map(string).collect();
            git(
                &g.project,
                &all.iter().map(String::as_str).collect::<Vec<_>>(),
            );
            Value::Null
        }
        "fingerprint" => {
            HASHED.with(|h| h.borrow_mut().clear());
            let value = m.project_fingerprint();
            let lines = HASHED.with(|h| h.borrow().iter().map(|l| mask_ctime(l).into()).collect());
            object([
                ("kind", value.chars().take(3).collect::<String>().into()),
                ("length", (sb_js::len16(&value) as f64).into()),
                ("lines", Value::Array(lines)),
            ])
        }
        "spec" => {
            let path = args
                .first()
                .and_then(Value::as_str)
                .map(|p| inside(&p.to_string_lossy()));
            spec_value(&m.player_run_spec(Some(cell), path.as_deref())?)
        }
        "oneRun" => m.sessions_one_run_asks_for(Some(cell))?.into(),
        "build" => {
            let built = m.measure_build(Some(cell)).await?;
            cell.with(|c| {
                super::assign::assign_milestone(c, "m1", &["buildVerdict"], |ms| {
                    ms.evidence.build_verdict = Some(built);
                })
            });
            object([("stored", g.stored())])
        }
        "playerRun" => {
            let mut wanted = arg(0).as_object().unwrap().clone();
            if let Some(path) = wanted.get("artifactPath") {
                let path = inside(&string(path));
                wanted.insert("artifactPath", Value::from(path));
            }
            if let Some(all) = wanted.get("artifacts").and_then(Value::as_array) {
                let all = all
                    .iter()
                    .map(|a| {
                        let mut a = a.as_object().unwrap().clone();
                        let path = inside(&string(a.get("artifactPath").unwrap()));
                        a.insert("artifactPath", Value::from(path));
                        Value::Object(a)
                    })
                    .collect();
                wanted.insert("artifacts", Value::Array(all));
            }
            let build = g.build_of(&Value::Object(wanted));
            let measured = m.measure_player_run(Some(cell), "m1", &build).await?;
            let verdict = measured.verdict.evidence.clone();
            cell.with(|c| {
                super::assign::assign_milestone(c, "m1", &["playerPlaythrough"], |ms| {
                    ms.evidence.player_playthrough = Some(verdict);
                })
            });
            object([
                ("unrunnableHere", or_null(measured.unrunnable_here)),
                ("missingRunner", or_null(measured.missing_runner)),
                ("stored", g.stored()),
            ])
        }
        "playthrough" => m.measure_playthrough(cell, "m1").evidence.found.into(),
        "probes" => {
            let revision = m.project_revision_async().await;
            let dirty = m.project_is_dirty_async().await;
            let state = m.project_repo_state_async().await;
            Value::Array(vec![
                (sb_js::len16(&revision) == 40 && revision.chars().all(hex_run)).into(),
                dirty.into(),
                match state {
                    RepoState::Revision => "revision",
                    RepoState::None => "none",
                    RepoState::Unknown => "unknown",
                }
                .into(),
            ])
        }
        "commit" => {
            let note = m.commit_milestone_work(cell, "m1").await?;
            let log =
                git(&g.project, &["log", "--format=%s%n%b--", "--name-status"]).map(|mut l| {
                    while l.contains("\n\n") {
                        l = l.replace("\n\n", "\n");
                    }
                    l
                });
            let status = git(&g.project, &["status", "--porcelain"]);
            let commits = cell.with(|c| {
                c.milestones[0]
                    .evidence
                    .commits
                    .as_ref()
                    .map_or(0, Vec::len)
            });
            object([
                ("note", mask_shas(&note.to_string_lossy()).into()),
                ("commits", (commits as f64).into()),
                ("log", or_null(log)),
                ("status", or_null(status)),
            ])
        }
        "repoChanged" => {
            let milestone = cell.with(|c| c.milestones[0].clone());
            m.repo_changed_since(&milestone).into()
        }
        "scope" => {
            let (compile, gates, output) = (arg(0), arg(1), arg(2));
            let checks = m.ensure_acceptance(cell, "m1").await?;
            let ctx = ScopeContext {
                gates: gates_of(&gates),
                compile: CompileVerdict {
                    ok: flag(&compile, "ok"),
                    ran: flag(&compile, "ran"),
                    errors: get(&compile, "errors").and_then(Value::as_number),
                    detail: text(&compile, "detail"),
                    refused: text(&compile, "refused"),
                    receipt: None,
                },
                tamper: Vec::new(),
                checks: Some(checks),
                output: output.as_str().unwrap().clone(),
                repaired: false,
            };
            let measured = m.measure_scope(cell, "m1", ctx).await?;
            let applied = if m.scope_gate_mode.as_str() == "on" {
                let (id, last) = cell.with(|c| {
                    let at = c.current_milestone as usize;
                    (
                        c.milestones[at].spec.id.clone(),
                        at + 1 >= c.milestones.len(),
                    )
                });
                let output = output.as_str().unwrap().clone();
                match m
                    .apply_scope_verdict(cell, &id, &measured, last, &output)
                    .await?
                {
                    Applied::Settled => "settled",
                    Applied::Continue => "continue",
                }
            } else {
                "continue"
            };
            let proofs = proofs_value(m.scope_delivery_proofs_of(cell, Some(&measured)));
            object([
                ("green", matches!(measured.judgement, Judgement::Green { .. }).into()),
                ("revision", measured.revision.clone().into()),
                ("applied", applied.into()),
                ("proofs", proofs),
                (
                    "sources",
                    g.mask(&Value::Array(g.side.all(
                        "SELECT milestone_id, path, sha256, meta_json, written_at FROM campaign_acceptance ORDER BY path",
                    ))),
                ),
                (
                    "judgements",
                    g.mask(&Value::Array(g.side.all(
                        "SELECT milestone_id, attempt_key, at, mode, green, state, basis, revision, reasons_json, caveats_json, input_json, input_sha256 FROM campaign_judgements ORDER BY rowid",
                    ))),
                ),
                ("stored", g.stored()),
            ])
        }
        "split" => match m.split_time_box(cell, "m1", arg(0).as_number().unwrap())? {
            None => Value::Null,
            Some(split) => {
                let rids = |rows: &[RequirementRow]| {
                    Value::Array(rows.iter().map(|r| r.rid.as_str().into()).collect())
                };
                object([
                    ("kept", rids(&split.kept)),
                    ("moved", rids(&split.moved)),
                    ("into", split.into.clone().into()),
                    ("stayed", rids(&split.stayed)),
                    ("stored", g.stored()),
                ])
            }
        },
        "ledger" => {
            let answer = match string(&args[0]).as_str() {
                "ensureLedger" => ledger_answer(m.ensure_ledger(cell).await?),
                "ensureLedgerRead" => ledger_answer(m.ensure_ledger_read(cell)?),
                "readLedger" => read_answer(&m.read_ledger(cell)?),
                "awaitingPromptNote" => m
                    .awaiting_prompt_note(cell)
                    .map_or(Value::Null, Value::from),
                "completeLedgerPassAfterSubmit" => {
                    let id = cell.with(|c| c.id.clone());
                    m.complete_ledger_pass_after_submit(&id).await?;
                    Value::Null
                }
                other => panic!("unknown ledger method {other}"),
            };
            let stored = if string(&args[0]) == "completeLedgerPassAfterSubmit" {
                g.row_now()
            } else {
                g.stored()
            };
            object([("answer", answer), ("stored", stored)])
        }
        "set" => {
            cell.with(|c| {
                for (key, value) in args[1].as_object().unwrap().iter() {
                    match key.to_string_lossy().as_str() {
                        "gddText" => c.gdd_text = Some(JsString::from(string(value))),
                        "gddSha256" => c.gdd_sha256 = Some(string(value)),
                        "gddRevision" => c.gdd_revision = value.as_number(),
                        "requirementsUnreadable" => c.requirements_unreadable = value.as_bool(),
                        other => panic!("unknown field {other}"),
                    }
                }
            });
            g.stored()
        }
        "ensureAcceptance" => {
            let checks = m.ensure_acceptance(cell, "m1").await?;
            let faults = checks
                .faults
                .iter()
                .map(|(rid, f)| Value::Array(vec![rid.as_str().into(), format!("{f:?}").into()]));
            let unbound = checks.unbound.iter().map(|(rid, why)| {
                Value::Array(vec![rid.as_str().into(), Value::from(why.clone())])
            });
            object([
                ("faults", Value::Array(faults.collect())),
                ("unbound", Value::Array(unbound.collect())),
                (
                    "sources",
                    g.mask(&Value::Array(g.side.all(
                        "SELECT milestone_id, path, sha256, meta_json, written_at FROM campaign_acceptance ORDER BY path",
                    ))),
                ),
                ("stored", g.stored()),
            ])
        }
        "written" => {
            let mut files = Vec::new();
            let dir = format!("{}/Assets/StradaAcceptance", g.project);
            listed(g, std::path::Path::new(&dir), &mut files);
            let log = git(&g.project, &["log", "--name-status", "--format=%s"]).unwrap();
            object([("files", Value::Array(files)), ("log", log.into())])
        }
        "review" => {
            let gate = m.review_as_gate(cell, "m1").await?;
            let mut out = Object::new();
            out.insert("changed", Value::from(gate.changed));
            if let Some(proof) = gate.proof {
                out.insert("proof", Value::from(proof));
            }
            out.insert("stored", g.stored());
            Value::Object(out)
        }
        other => panic!("unknown step {other}"),
    })
}

async fn advance_to(at: f64) {
    let mut ahead = at - sb_rt::date_now();
    while ahead > 0.0 {
        sb_rt::sleep(ahead.min(2_147_483_647.0)).await;
        ahead = at - sb_rt::date_now();
    }
}

const FAKE_GIT: &str = "CAM4_FAKE_GIT";

/// What the recording git was asked since the last call, when one stands first on `PATH`.
fn asked() -> Option<Vec<String>> {
    let file = PathBuf::from(std::env::var(FAKE_GIT).ok()?).join("argv");
    let lines = std::fs::read_to_string(&file).ok()?;
    std::fs::remove_file(file).unwrap();
    Some(lines.lines().map(str::to_owned).collect())
}

async fn play(input: Value, pinned: bool) -> Value {
    // A git probe waits for its child under a timer, which a virtual clock would run out at once;
    // those cases read no date.
    if pinned {
        sb_rt::use_virtual_time();
        advance_to(T0).await;
    }
    let world: Rc<World> = Rc::default();
    let g = ground(&input, world.clone());
    let (storage, row) = (g.storage.clone(), g.row.clone());
    let side = Side {
        db: g.side.db.clone(),
        handle: g.side.handle.clone(),
    };
    let decode = Ground {
        _root: TempDir::new().unwrap(),
        project: g.project.clone(),
        side,
        storage,
        script: g.script.clone(),
        manager: g.manager.clone(),
        row,
        cell: g.cell.clone(),
    };
    BUILDS.with(|b| *b.borrow_mut() = Some(Box::new(move |v| decode.build_of(v))));
    let mut results = Vec::new();
    for entry in input.get("steps").and_then(Value::as_array).unwrap() {
        g.script.log.borrow_mut().clear();
        let entry = entry.as_array().unwrap();
        let op = string(&entry[0]);
        asked();
        let (out, error) = match step(&g, &world, &op, &entry[1..]).await {
            Ok(out) => (out, Value::Null),
            Err(error) => (Value::Null, error.message().into()),
        };
        let mut log = g.script.log.borrow().clone();
        if op != "file"
            && op != "git"
            && let Some(mut lines) = asked()
        {
            // The probes run side by side; a commit's commands run one after another.
            if op == "probes" {
                lines.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            }
            let lines = lines.iter().map(|l| mask_shas(l).into()).collect();
            log.push(Value::Array(vec!["argv".into(), Value::Array(lines)]));
        }
        let log = Value::Array(log);
        results.push(object([
            ("out", g.mask(&out)),
            ("error", error),
            ("log", g.mask(&log)),
        ]));
    }
    BUILDS.with(|b| *b.borrow_mut() = None);
    set_part3_others(None);
    g.manager.dispose().unwrap().await;
    Value::Array(results)
}

/// The store's typed build and play-through records hold their keys in one order of their own;
/// the original keeps the order each producer wrote them in. Compared without it, both sides.
fn unordered_evidence(value: &Value) -> Value {
    match value {
        Value::Array(all) => Value::Array(all.iter().map(unordered_evidence).collect()),
        Value::Object(held) => Value::Object(
            held.iter()
                .map(|(k, v)| {
                    let key = k.to_string_lossy();
                    let v = match key.as_str() {
                        "buildVerdict" | "playerPlaythrough" | "playerRunsByTarget" => sorted(v),
                        "milestones_json" => {
                            let text = v.as_str().unwrap().to_string_lossy();
                            let ladder = sb_js::json::parse(&text).unwrap();
                            unordered_evidence(&ladder)
                        }
                        _ => unordered_evidence(v),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(all) => Value::Array(all.iter().map(sorted).collect()),
        Value::Object(held) => {
            let mut keys: Vec<(JsString, &Value)> =
                held.iter().map(|(k, v)| (k.clone(), v)).collect();
            keys.sort_by_key(|(k, _)| k.to_string_lossy());
            Value::Object(keys.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        other => other.clone(),
    }
}

fn run(case: &Case) -> Outcome {
    let input = case.input.clone();
    if let Ok(dir) = std::env::var(FAKE_GIT) {
        let status = PathBuf::from(dir).join("status");
        let _ = std::fs::remove_file(&status);
        let setup = input.get("setup").unwrap();
        if let Some(text) = get(setup, "fakeGit").map(string).filter(|t| !t.is_empty()) {
            std::fs::write(status, text).unwrap();
        }
    }
    let pinned = !case.name.starts_with("git:") && !case.name.starts_with("argv:");
    let out = sb_rt::run(play(input, pinned)).unwrap();
    // `CAM4_DUMP=<dir>` writes what this run gave, to compare by hand.
    if let Ok(dir) = std::env::var("CAM4_DUMP") {
        let file = format!("{dir}/{}.json", case.name.replace(['/', ' ', ':'], "_"));
        std::fs::write(file, &*sb_js::json::stringify(&out).unwrap()).unwrap();
    }
    Outcome::Ok(unordered_evidence(&out))
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-campaign/W9-CAM4/part3.json")
}

/// The cases that need a `git` of their own on `PATH`, or the others.
fn replay_cases(fake_git: bool) {
    let mut cases = sb_replay::load_here(&fixture_path()).unwrap();
    cases.retain(|c| c.name.starts_with("argv:") == fake_git);
    assert!(!cases.is_empty());
    for case in &mut cases {
        if let Outcome::Ok(value) = &case.expect {
            case.expect = Outcome::Ok(unordered_evidence(value));
        }
    }
    let report = sb_replay::replay(&cases, run);
    assert!(
        report.failed == 0,
        "{} of {} cases differ; first difference: {:?}",
        report.failed,
        report.total,
        report.first
    );
}

#[test]
fn part_three_does_as_the_original() {
    replay_cases(false);
}

/// The argument lists, and `status` output in CRLF with Windows spelling. Runs itself again with a
/// recording git first on `PATH`, which no thread of this process may change.
#[cfg(unix)]
#[test]
fn git_is_asked_what_the_original_asks() {
    use std::os::unix::fs::PermissionsExt as _;
    if std::env::var(FAKE_GIT).is_ok() {
        return replay_cases(true);
    }
    let dir = TempDir::new().unwrap();
    let found = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(found.stdout).unwrap();
    let script = format!(
        r#"#!/bin/sh
dir=$(dirname "$0")
line=""
for a in "$@"; do line="$line[$(printf '%s' "$a" | tr '\n' '~')]"; done
printf '%s\n' "$line" >> "$dir/argv"
case " $* " in *" status "*) if [ -f "$dir/status" ]; then cat "$dir/status"; exit 0; fi ;; esac
exec "{}" "$@"
"#,
        real.trim()
    );
    let git = PathBuf::from(dir.path()).join("git");
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.path(), std::env::var("PATH").unwrap());
    let name = "campaign::campaign_manager::tests_part3::git_is_asked_what_the_original_asks";
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("PATH", path)
        .env(FAKE_GIT, dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stdout);
    let complained = String::from_utf8_lossy(&ran.stderr);
    assert!(
        ran.status.success() && said.contains("1 passed"),
        "{said}\n{complained}"
    );
}

/// A project with these files and a manager over it, the campaign row a recorded one.
fn bare(files: &[[&str; 2]], lock_timeout_ms: Option<f64>) -> (Ground, Rc<World>) {
    let cases = sb_replay::load_here(&fixture_path()).unwrap();
    let recorded = cases
        .iter()
        .find(|c| c.name == "git: no repository")
        .unwrap();
    let listed = files
        .iter()
        .map(|f| Value::Array(vec![f[0].into(), f[1].into()]))
        .collect();
    let input = object([
        (
            "setup",
            object([
                ("files", Value::Array(listed)),
                (
                    "lockTimeoutMs",
                    lock_timeout_ms.map_or(Value::Null, Value::from),
                ),
            ]),
        ),
        ("row", recorded.input.get("row").unwrap().clone()),
    ]);
    let world: Rc<World> = Rc::default();
    (ground(&input, world.clone()), world)
}

async fn close(g: Ground) {
    set_part3_others(None);
    g.manager.dispose().unwrap().await;
}

/// `campaign-manager.test.ts:4606`: a same-length rewrite moves the fingerprint, a symlink cycle
/// is walked once, build folders are skipped at the root only.
#[test]
fn the_fingerprint_sees_content_and_walks_a_cycle_once() {
    sb_rt::run(async {
        let (g, _world) = bare(
            &[
                ["Assets/Game.cs", "class Game { int x = 1; }"],
                ["Assets/Library/Util.cs", "class Util {}"],
                ["Library/cache.bin", "cache"],
            ],
            None,
        );
        let put = |rel: &str, content: &str| {
            std::fs::write(format!("{}/{rel}", g.project), content).unwrap();
        };
        let fingerprint = || g.manager.project_fingerprint();
        let first = fingerprint();
        assert!(
            first.starts_with("fp:") && sb_js::len16(&first) == 67,
            "{first}"
        );
        assert_eq!(fingerprint(), first);
        put("Library/cache.bin", "CACHE");
        assert_eq!(fingerprint(), first);
        put("Assets/Library/Util.cs", "class Util { }");
        let changed = fingerprint();
        assert_ne!(changed, first);
        // The mtime is put back: the bytes and the ctime still tell.
        let game = format!("{}/Assets/Game.cs", g.project);
        let before = std::fs::metadata(&game).unwrap().modified().unwrap();
        put("Assets/Game.cs", "class Game { int x = 2; }");
        let file = std::fs::File::options().write(true).open(&game).unwrap();
        file.set_modified(before).unwrap();
        assert_ne!(fingerprint(), changed);
        for link in ["a", "b"] {
            std::os::unix::fs::symlink(&g.project, format!("{}/Assets/{link}", g.project)).unwrap();
        }
        let looped = fingerprint();
        assert!(looped.starts_with("fp:"), "{looped}");
        assert_eq!(fingerprint(), looped);
        close(g).await;
    })
    .unwrap();
}

/// `campaign-fingerprint-coarse-clock.test.ts:195`: a tree that settled before the walk has no
/// file read.
#[test]
fn a_settled_tree_is_not_read() {
    sb_rt::run(async {
        let (g, _world) = bare(&[["Assets/Game.cs", "class Game { int x = 1; }"]], None);
        sb_rt::use_virtual_time();
        // An hour past both the files' stamps and the clock that gave them their ctime.
        advance_to(sb_rt::date_now().max(T0) + 3_600_000.0).await;
        HASHED.with(|h| h.borrow_mut().clear());
        let settled = g.manager.project_fingerprint();
        assert!(settled.starts_with("fp:"), "{settled}");
        assert_eq!(g.manager.project_fingerprint(), settled);
        let read = HASHED.with(|h| h.borrow().iter().any(|l| l.contains(":bytes=")));
        assert!(!read, "a settled file was read");
        close(g).await;
    })
    .unwrap();
}

/// `campaign-fingerprint-coarse-clock.test.ts:183`: a FIFO just made is fingerprinted by its
/// stamps and never opened (opening it would block until a writer came).
#[test]
fn a_fresh_fifo_is_not_opened() {
    sb_rt::run(async {
        let (g, _world) = bare(&[["Assets/Game.cs", "class Game { int x = 1; }"]], None);
        let made = Command::new("mkfifo")
            .arg(format!("{}/Assets/pipe", g.project))
            .status()
            .unwrap();
        assert!(made.success());
        assert!(g.manager.project_fingerprint().starts_with("fp:"));
        close(g).await;
    })
    .unwrap();
}

/// `campaign-manager.test.ts:6001`: no commit without the project write lock.
#[test]
fn a_held_write_lock_commits_nothing() {
    sb_rt::run(async {
        let (g, _world) = bare(&[["work.cs", "the sprint's work"]], Some(50.0));
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.email=a@b",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "first",
                "--allow-empty",
            ],
        ] {
            git(&g.project, args).unwrap();
        }
        let held = sb_rt::common::project_write_lock::acquire_project_write_lock(
            &g.project,
            Default::default(),
        )
        .await;
        assert!(held.acquired);
        let note = g
            .manager
            .commit_milestone_work(&g.cell, "m1")
            .await
            .unwrap();
        assert!(note.to_string_lossy().contains("SKIPPED"), "{note:?}");
        let status = git(&g.project, &["status", "--porcelain"]).unwrap();
        assert!(status.contains("work.cs"), "{status}");
        let log = git(&g.project, &["log", "--oneline"]).unwrap();
        assert_eq!(log.trim().lines().count(), 1, "{log}");
        close(g).await;
        held.release();
    })
    .unwrap();
}
