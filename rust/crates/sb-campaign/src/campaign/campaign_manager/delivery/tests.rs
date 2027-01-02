//! The recorded runs of part 4 of the class over invented finished campaigns
//! (`fixtures/sb-campaign/W9-CAM5/record-part4.ts`).

#![allow(clippy::unwrap_used, clippy::unimplemented)]

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::device_run::{DeviceInstaller, InstallAnswer, MobilePlatform};
use sb_acceptance::campaign::model::{
    Campaign, CampaignMilestone, CompileVerdict as StoredVerdict,
};
use sb_acceptance::campaign::playmode_run::PlaymodeRunEvidence;
use sb_acceptance::campaign::producer_evidence::EvidenceDecision;
use sb_acceptance::campaign::requirement_ledger::LedgerReadOptions;
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_acceptance::campaign::types::PlannedLadder;
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::json::{Object, Value};
use sb_js::{JsString, date, number};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};
use sb_sqlite::{Db, Handle, Param};
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::super::manager::PlayerFailure;
use super::super::manager::{CampaignSpend, RunAnswer};
use super::super::part3_calls;
use super::super::parts::{OtherParts, SettleWork};
use super::super::planning::CampaignPlanning;
use super::super::scope_service::CompileVerdict;
use super::super::stubs_cam4::LedgerOutcome;
use super::super::stubs_cam5::{Amended, NamedGdd};
use super::super::tasks::{CampaignTasks, SettleListener};
use super::super::{CampaignCell, CampaignManager, CampaignManagerOptions};
use super::history::HowToRun;
use super::{Cam4Parts, LedgerRead, RepoState, set_run_ids};
use crate::Error;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};
use crate::re::{Rx, js_regex};
use sb_acceptance::campaign::producer_evidence::{EvidenceKind, EvidenceMedium, RequestedSessions};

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

fn flag(value: &Value, key: &str) -> Option<bool> {
    get(value, key).and_then(Value::as_bool)
}

fn num(value: &Value, key: &str) -> Option<f64> {
    get(value, key).and_then(Value::as_number)
}

fn array(value: Option<&Value>) -> Vec<Value> {
    value
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn strings(value: Option<&Value>) -> Vec<JsString> {
    array(value)
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn texts(list: &[JsString]) -> Value {
    Value::Array(list.iter().cloned().map(Value::from).collect())
}

fn words(list: &[String]) -> Value {
    Value::Array(list.iter().map(|s| Value::from(s.as_str())).collect())
}

/// An object of the fields that are set.
fn fields(entries: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

/// What a scenario tells the fakes to answer, and what they were asked.
struct World {
    log: RefCell<Vec<Value>>,
    answers: RefCell<Object>,
    parts: Value,
    base: f64,
    manager: RefCell<std::rc::Weak<CampaignManager>>,
}

impl World {
    fn log<const N: usize>(&self, entry: [Value; N]) {
        self.log.borrow_mut().push(Value::Array(entry.into()));
    }

    /// The next answer a scenario queued under `name`.
    fn next(&self, name: &str) -> Result<Option<Value>, AppError> {
        let mut answers = self.answers.borrow_mut();
        let mut queue = array(answers.get(name));
        if queue.is_empty() {
            return Ok(None);
        }
        let next = queue.remove(0);
        answers.insert(name, Value::Array(queue));
        if let Some(message) = plain(&next, "throw") {
            return Err(AppError::new(message));
        }
        if let Some(message) = text(&next, "throw") {
            return Err(AppError::new(message.to_string_lossy()));
        }
        Ok(Some(next))
    }

    fn revision(&self) -> Result<String, Error> {
        let next = self.next("revision").map_err(Error::from)?;
        Ok(next.map_or_else(
            || plain(&self.parts, "revisionText").unwrap_or_else(|| "abc123".into()),
            |v| string(&v),
        ))
    }

    fn repo(&self) -> RepoState {
        match plain(&self.parts, "repo").as_deref() {
            Some("none") => RepoState::None,
            Some("unknown") => RepoState::Unknown,
            _ => RepoState::Revision,
        }
    }

    fn dirty(&self) -> bool {
        flag(&self.parts, "dirty").unwrap_or(false)
    }
}

struct Fake(Rc<World>);

#[async_trait::async_trait(?Send)]
impl Cam4Parts for Fake {
    fn project_fingerprint(&self) -> Result<String, Error> {
        Ok(plain(&self.0.parts, "fingerprint").unwrap_or_else(|| "fp".into()))
    }
    async fn project_revision_async(&self) -> Result<String, Error> {
        self.0.revision()
    }
    async fn project_is_dirty_async(&self) -> Result<bool, Error> {
        Ok(self.0.dirty())
    }
    async fn project_repo_state_async(&self) -> Result<RepoState, Error> {
        Ok(self.0.repo())
    }
    async fn digest_artifact(&self, path: Option<&JsString>) -> Result<Option<String>, Error> {
        Ok(path.map(|_| "d1".to_owned()))
    }
    fn sprint_start_ms(&self, milestone: &CampaignMilestone) -> Result<f64, Error> {
        Ok(milestone.evidence.started_at_ms.unwrap_or(0.0))
    }
    fn verified_sessions_for(
        &self,
        _campaign: &Campaign,
        _artifact_path: Option<&JsString>,
    ) -> Result<Vec<f64>, Error> {
        Ok(array(get(&self.0.parts, "verified"))
            .iter()
            .filter_map(Value::as_number)
            .collect())
    }
    fn sessions_one_run_asks_for(&self, _campaign: &Campaign) -> Result<f64, Error> {
        Ok(num(&self.0.parts, "asks").unwrap_or(3.0))
    }
    fn refused_proof(&self, decision: Option<&EvidenceDecision>, what: &str) -> Option<JsString> {
        match decision {
            Some(EvidenceDecision::Refused { refusal, .. })
                if flag(&self.0.parts, "refuses") == Some(true) =>
            {
                Some(format!("the {what} proof was refused: {}", refusal.as_str()).into())
            }
            _ => None,
        }
    }
    fn awaiting_prompt_note(&self, _campaign: &CampaignCell) -> Result<Option<JsString>, Error> {
        Ok(text(&self.0.parts, "note"))
    }
    fn read_ledger(&self, _campaign: &CampaignCell) -> Result<LedgerRead, Error> {
        Ok(LedgerRead::default())
    }
}

#[async_trait::async_trait(?Send)]
impl OtherParts for Fake {
    async fn project_revision(&self) -> Result<String, Error> {
        self.0.revision()
    }
    fn submit_current_milestone(&self, _: &CampaignCell, _: Option<bool>) -> Result<(), Error> {
        unimplemented!()
    }
    fn enqueue_settle(&self, _: &str, _: SettleWork) {
        unimplemented!()
    }
    async fn handle_task_settled(&self, _: &str, _: TaskStatus, _: &JsString) -> Result<(), Error> {
        unimplemented!()
    }
    async fn on_draft_settled(
        &self,
        _: &CampaignCell,
        _: TaskStatus,
        _: &JsString,
    ) -> Result<(), Error> {
        unimplemented!()
    }
    async fn on_milestone_outcome(
        &self,
        _: &CampaignCell,
        _: &str,
        _: TaskStatus,
        _: &JsString,
        _: bool,
    ) -> Result<(), Error> {
        unimplemented!()
    }
    async fn ensure_ledger(&self, _: &CampaignCell) -> Result<LedgerOutcome, Error> {
        unimplemented!()
    }
    fn ensure_ledger_read(&self, _: &CampaignCell) -> Result<LedgerOutcome, Error> {
        unimplemented!()
    }
    async fn complete_ledger_pass_after_submit(&self, _: &str) -> Result<(), Error> {
        unimplemented!()
    }
    fn ledger_options(&self, _: &CampaignCell) -> Result<LedgerReadOptions, Error> {
        unimplemented!()
    }
    fn amend_approved_gdd(&self, _: &str) -> Result<Option<Amended>, Error> {
        unimplemented!()
    }
    async fn gather_independent_review(&self, _: &CampaignCell) -> Result<(), Error> {
        unimplemented!()
    }
    async fn build_delivery_report(&self, _: &CampaignCell, _: bool) -> Result<JsString, Error> {
        unimplemented!()
    }
    fn find_newest_gdd_path(&self, _: Option<f64>) -> Result<Option<String>, Error> {
        unimplemented!()
    }
    fn read_named_gdd(&self, _: &str) -> Result<NamedGdd, Error> {
        unimplemented!()
    }
    fn persist_supplied_gdd(
        &self,
        _: &JsString,
        _: &str,
        _: Option<bool>,
    ) -> Result<Option<String>, Error> {
        unimplemented!()
    }
    fn record_campaign_history(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let manager = self.0.manager.borrow().upgrade().unwrap();
        manager.record_campaign_history(campaign)
    }
}

struct Tasks {
    tasks: Vec<Task>,
}

impl CampaignTasks for Tasks {
    fn submit(&self, _: &str, _: &str, _: &JsString, _: SubmitOptions) -> Result<Task, AppError> {
        unimplemented!()
    }
    fn get_status(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        Ok(self.tasks.iter().find(|t| t.id == task_id).cloned())
    }
    fn find_latest_lineage_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn find_lineage_root_id(&self, _: &str) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    fn is_in_lineage(&self, _: &str, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    fn lineage_has_deliberate_stop(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    fn list_live_in_lineage(&self, _: &str) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_tasks(&self, _: &str, _: f64) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn cancel(&self, _: &str, _: Option<TaskCancelReason>) -> Result<bool, AppError> {
        Ok(false)
    }
    fn resume_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn retry_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn prior_progress_summary(&self, _: &str) -> Result<JsString, AppError> {
        Ok(JsString::new())
    }
    fn on(&self, _: &'static str, _: SettleListener) -> u64 {
        0
    }
    fn off(&self, _: &'static str, _: u64) {}
}

struct NoDevice;

impl DeviceInstaller for NoDevice {
    fn names_a_device(&self) -> bool {
        false
    }
    fn install(
        &self,
        _: &str,
        _: &JsString,
        _: MobilePlatform,
        _: &str,
    ) -> sb_rt::Task<Result<InstallAnswer, AppError>> {
        unimplemented!()
    }
}

fn task_of(id: &str, created_at: f64) -> Task {
    Task {
        estimated_cost_usd: None,
        id: id.to_owned(),
        chat_id: "c1".to_owned(),
        channel_type: String::new(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: JsString::new(),
        status: TaskStatus::Completed,
        prompt: "sprint".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at,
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

fn ladder(milestones: &[CoverageMilestone]) -> Value {
    Value::Array(
        milestones
            .iter()
            .map(|m| {
                Value::Array(vec![
                    m.title.clone().into(),
                    or_null(m.evidence.status.clone()),
                ])
            })
            .collect(),
    )
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for Fake {
    async fn plan_milestones(
        &self,
        _: &JsString,
        _: Option<&JsString>,
        _: Option<&JsString>,
        _: Option<sb_config::config::scope_gate_mode::ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        unimplemented!()
    }

    async fn complete(&self, _: &str, _: &JsString) -> Result<JsString, Error> {
        unimplemented!()
    }

    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        milestones: &[CoverageMilestone],
        options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        self.0.log([
            "resolve".into(),
            gdd_text.clone().into(),
            texts(requirements),
            ladder(milestones),
            or_null(options.and_then(|o| o.revision.clone())),
        ]);
        let answer = self.0.next("resolve")?;
        Ok(match answer {
            Some(a) => CoverageGaps {
                closed: strings(a.get("closed")),
                open: strings(a.get("open")),
                unasked: strings(a.get("unasked")),
            },
            None => CoverageGaps {
                closed: Vec::new(),
                open: requirements.to_vec(),
                unasked: Vec::new(),
            },
        })
    }

    async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        let identity = fields(vec![
            ("gddSha256", options.gdd_sha256.clone().map(Value::from)),
            ("gddRevision", options.gdd_revision.map(Value::from)),
            (
                "treeRevision",
                options.tree_revision.clone().map(Value::from),
            ),
        ]);
        self.0.log([
            "audit".into(),
            gdd_text.clone().into(),
            ladder(milestones),
            identity,
        ]);
        Ok(strings(self.0.next("audit")?.as_ref()))
    }
}

struct Side {
    db: Db,
    handle: Handle,
}

impl Side {
    fn exec(&self, sql: &str) {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }
}

/// The rows of a database a manager wrote, or nothing when there is none.
fn rows(db: &Db, path: &str, sql: &'static str) -> Value {
    if !Path::new(path).is_file() {
        return Value::Null;
    }
    let Ok(handle) = db.open(path) else {
        return Value::Null;
    };
    match db.with(&handle, move |c| sb_sqlite::all(c, sql, &[])) {
        Ok(rows) => Value::Array(rows.into_iter().map(Value::Object).collect()),
        Err(_) => Value::Null,
    }
}

js_regex!(TIME_TOKEN, r"@(-?\d+)@", "g");

fn big() -> String {
    format!("# Big\n{}", "rule line\n".repeat(45_000))
}

/// The stored text of the recording with this run's folder and times.
fn placed(value: &str, root: &str, base: f64) -> String {
    // A stored column that holds JSON holds a folder as JSON writes it: a `\` is two.
    let json = value.starts_with('{') || value.starts_with('[');
    let root = if json {
        root.replace('\\', r"\\")
    } else {
        root.to_owned()
    };
    let value = value.replace("<big>", &big()).replace("<root>", &root);
    let units: Vec<u16> = value.encode_utf16().collect();
    let out = TIME_TOKEN
        .sub_fn(&units, &mut |found, input| {
            let offset = String::from_utf16_lossy(found.group(input, 1).unwrap_or_default());
            let at = base + offset.parse::<f64>().unwrap();
            number::number_to_string(at).encode_utf16().collect()
        })
        .unwrap();
    String::from_utf16_lossy(&out)
}

fn insert(side: &Side, table: &str, row: &Value, root: &str, base: f64) {
    let row = row.as_object().unwrap();
    let mut names = Vec::new();
    let mut values = Vec::new();
    for (key, value) in row.iter() {
        names.push(key.to_string_lossy());
        values.push(match value {
            Value::String(s) => {
                let raw = s.to_string_lossy();
                let at = raw
                    .strip_prefix('@')
                    .and_then(|r| r.strip_suffix('@'))
                    .and_then(|r| r.parse::<f64>().ok());
                match at {
                    Some(offset) => Bound::Value(Value::from(base + offset)),
                    None => Bound::Value(Value::from(placed(&raw, root, base).as_str())),
                }
            }
            Value::Object(_) => Bound::Blob(plain(value, "blob").unwrap().into_bytes()),
            other => Bound::Value(other.clone()),
        });
    }
    let sql = format!(
        "INSERT OR REPLACE INTO {table} ({}) VALUES ({})",
        names.join(", "),
        vec!["?"; names.len()].join(", ")
    );
    side.db
        .with(&side.handle, move |c| {
            let params: Vec<Param<'_>> = values
                .iter()
                .map(|v| match v {
                    Bound::Value(v) => Param::Value(v),
                    Bound::Blob(b) => Param::Blob(b),
                })
                .collect();
            sb_sqlite::run_bound(c, &sql, &params)
        })
        .unwrap();
}

/// One parameter of a recorded row.
enum Bound {
    Value(Value),
    Blob(Vec<u8>),
}

fn put(project: &str, path: &str, spec: &Value, base: f64) {
    let file = Path::new(project).join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let body = if let Some(s) = spec.as_str() {
        s.to_string_lossy().into_bytes()
    } else if let Some(b64) = plain(spec, "b64") {
        base64(&b64)
    } else if let Some(body) = plain(spec, "text") {
        body.into_bytes()
    } else {
        plain(spec, "fill")
            .unwrap_or_else(|| "a".into())
            .repeat(num(spec, "size").unwrap_or(0.0) as usize)
            .into_bytes()
    };
    std::fs::write(&file, body).unwrap();
    let at = base + num(spec, "at").unwrap_or(-100_000.0);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(at as u64))
        .unwrap();
}

fn base64(text: &str) -> Vec<u8> {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut bits, mut have) = (0_u32, 0);
    for byte in text.bytes() {
        let Some(value) = ABC.iter().position(|&c| c == byte) else {
            continue;
        };
        bits = (bits << 6) | value as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

fn git(project: &str, args: &[&str], date: Option<&str>) -> String {
    let mut command = std::process::Command::new("git");
    command
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(project)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    if let Some(date) = date {
        command
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
    }
    let out = command.output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn iso(ms: f64) -> String {
    date::to_iso_string(ms).unwrap()
}

fn suite_runner(world: &Rc<World>) -> super::super::manager::RunPlaymodeSuite {
    let world = world.clone();
    Rc::new(move |root: String, run_id: String| {
        let world = world.clone();
        Box::pin(async move {
            world.log(["suite".into(), root.as_str().into(), run_id.as_str().into()]);
            let said = world.next("suite")?.unwrap_or_else(|| object([]));
            if let Some(record) = get(&said, "record") {
                let after = num(&said, "after").unwrap_or(1000.0);
                let body = match record.as_str() {
                    Some(s) => s.to_string_lossy(),
                    None => {
                        let mut out = Object::new();
                        out.insert("runId", Value::from(run_id.as_str()));
                        out.insert("measuredAt", Value::from(iso(sb_rt::date_now() + after)));
                        for (key, value) in record.as_object().unwrap().iter() {
                            out.insert(key.clone(), value.clone());
                        }
                        sb_js::json::stringify(&Value::Object(out)).unwrap()
                    }
                };
                let spec = object([("text", body.into()), ("at", after.into())]);
                // The file's time is the recording's: from the run's start.
                put(
                    &root,
                    "Recordings/tests/playmode-last.json",
                    &spec,
                    sb_rt::date_now(),
                );
            }
            sb_rt::sleep(2000.0).await;
            Ok(Some(RunAnswer {
                receipt: text(&said, "receipt"),
                detail: text(&said, "detail"),
            }))
        })
    })
}

fn run_evidence(e: &PlaymodeRunEvidence) -> Value {
    let s = |v: &Option<JsString>| v.clone().map(Value::from);
    let n = |v: Option<f64>| v.map(Value::from);
    let b = |v: Option<bool>| v.map(Value::from);
    fields(vec![
        ("found", Some(e.found.into())),
        ("stale", b(e.stale)),
        ("malformed", b(e.malformed)),
        ("stampMissing", b(e.stamp_missing)),
        ("runId", s(&e.run_id)),
        ("green", b(e.green)),
        ("redOnlyByFailures", b(e.red_only_by_failures)),
        ("total", n(e.total)),
        ("passed", n(e.passed)),
        ("failed", n(e.failed)),
        ("skipped", n(e.skipped)),
        ("failedNames", e.failed_names.as_deref().map(texts)),
        ("unfiltered", b(e.unfiltered)),
        ("filter", s(&e.filter)),
        ("measuredAt", s(&e.measured_at)),
        ("detail", s(&e.detail)),
    ])
}

fn compiled(v: &CompileVerdict) -> Value {
    // One fixed order, the recorder's `ordered`.
    fields(vec![
        ("ok", Some(v.ok.into())),
        ("receipt", v.receipt.clone().map(Value::from)),
        ("ran", Some(v.ran.into())),
        ("errors", v.errors.map(Value::from)),
        ("detail", v.detail.clone().map(Value::from)),
        ("refused", v.refused.clone().map(Value::from)),
    ])
}

fn how_to(h: &HowToRun) -> Value {
    fields(vec![
        ("path", h.path.as_deref().map(Value::from)),
        ("note", h.note.as_deref().map(Value::from)),
        ("line", Some(h.line.clone().into())),
    ])
}

struct Run {
    world: Rc<World>,
    manager: Rc<CampaignManager>,
    held: CampaignCell,
    side: Side,
    db: Db,
    root: String,
    project: String,
    campaign_id: String,
}

impl Run {
    fn reload(&mut self) {
        let stored = self.manager.storage.get(&self.campaign_id).unwrap();
        self.held = CampaignCell::new(stored.unwrap());
    }

    fn milestone(&self, at: &Value) -> CampaignMilestone {
        self.held.with(|c| {
            let at = at
                .as_number()
                .map_or(c.milestones.len() - 1, |n| n as usize);
            c.milestones[at].clone()
        })
    }

    async fn step(&mut self, step: &[Value]) -> Result<Value, Error> {
        let arg = |i: usize| step.get(i).cloned().unwrap_or(Value::Null);
        let word = |i: usize| string(&arg(i));
        let maybe = |i: usize| arg(i).as_str().map(JsString::to_string_lossy);
        let manager = self.manager.clone();
        let snapshot = || self.held.with(|c| c.campaign.clone());
        Ok(match word(0).as_str() {
            "report" => manager
                .build_delivery_report(&self.held, arg(1).as_bool() == Some(true))
                .await?
                .into(),
            "howTo" => {
                let how = manager.write_how_to_run(&snapshot())?;
                let file = std::fs::read_to_string(format!("{}/HOW_TO_RUN.md", self.project));
                Value::Array(vec![how_to(&how), or_null(file.ok())])
            }
            "entry" => manager.describe_entry_point()?.into(),
            "packages" => manager
                .describe_delivery_packages(arg(1).as_number(), maybe(2).as_deref())
                .to_value(),
            "readPackage" => manager
                .read_delivery_package(&self.campaign_id, arg(1).as_number())
                .map_or(Value::Null, |s| {
                    object([
                        ("revision", s.revision.into()),
                        ("storedAt", s.stored_at.into()),
                        ("documentSha256", s.document_sha256.into()),
                        ("package", s.package.to_value()),
                    ])
                }),
            "receipts" => texts(&manager.describe_receipts(&snapshot())),
            "review" => {
                let o = manager.gather_independent_review(&self.held).await?;
                object([
                    ("reopened", words(&o.reopened)),
                    ("added", words(&o.added)),
                    ("disclosed", texts(&o.disclosed)),
                    ("changed", (o.changed as f64).into()),
                ])
            }
            "structure" => {
                let s = manager.measure_delivery_structure(&snapshot())?;
                fields(vec![
                    ("refusal", s.refusal.map(Value::from)),
                    ("lines", Some(texts(&s.lines))),
                ])
            }
            "attach" => {
                let id = self.milestone(&arg(1)).spec.id;
                manager.attach_structure_measurement(&self.held, &id)?;
                self.milestone(&arg(1)).spec.prompt.into()
            }
            "suite" => {
                let id = self.milestone(&arg(1)).spec.id;
                let out = manager.measure_delivery_suite(&self.held, &id).await?;
                fields(vec![
                    ("run", Some(run_evidence(&out.run))),
                    ("missing", out.missing.map(Value::from)),
                ])
            }
            "compile" => {
                let id = self.milestone(&arg(1)).spec.id;
                compiled(&manager.measure_compile(Some(&self.held), Some(&id)).await)
            }
            "compileAlone" => compiled(&manager.measure_compile(None, None).await),
            "placeholder" => {
                manager
                    .measure_placeholder_art(&self.campaign_id)
                    .map_or(Value::Null, |p| {
                        object([
                            ("sprites", p.sprites.into()),
                            ("placeholders", p.placeholders.into()),
                        ])
                    })
            }
            "artGate" => {
                or_null(manager.placeholder_art_gate(&snapshot(), &self.milestone(&arg(1)))?)
            }
            "capture" => manager
                .fresh_capture_evidence(&self.milestone(&arg(1)))?
                .into(),
            "count" => manager.count_capture_files()?.into(),
            "prose" => manager.changed_only_prose(&self.milestone(&arg(1))).into(),
            "claims" => {
                let m = self.milestone(&arg(1));
                let out = manager.measure_gdd_claims(
                    &self.held,
                    m.evidence.playthrough_verdict.as_ref(),
                    m.evidence.player_playthrough.as_ref(),
                    m.evidence.build_verdict.as_ref(),
                )?;
                fields(vec![
                    ("lines", Some(texts(&out.lines))),
                    ("refusal", out.refusal.map(Value::from)),
                ])
            }
            "next" => {
                let id = self.milestone(&arg(1)).spec.id;
                self.held
                    .with(|c| manager.next_outstanding_milestone(c, &id))
                    .into()
            }
            "open" => {
                let out = manager.open_requirements(&self.held).await?;
                fields(vec![
                    ("open", Some(texts(&out.open))),
                    ("auditFailed", out.audit_failed.map(Value::from)),
                ])
            }
            "remediate" => match manager.build_coverage_remediation(&self.held).await? {
                None => Value::Null,
                Some(sprints) => {
                    let listed = sprints
                        .iter()
                        .map(|m| {
                            Value::Array(vec![
                                m.spec.id.as_str().into(),
                                m.spec.title.clone().into(),
                                m.spec.prompt.clone().into(),
                                or_null(m.spec.coverage_gap.clone()),
                                m.spec.requirement_ids.as_deref().map_or(Value::Null, words),
                                m.status.as_str().into(),
                                m.budgets.attempts.into(),
                                or_null(m.spec.from_audit),
                            ])
                        })
                        .collect();
                    self.held
                        .with(|c| manager.schedule_before_final(c, sprints));
                    Value::Array(listed)
                }
            },
            "compileStore" => {
                let id = self.milestone(&arg(1)).spec.id;
                let v = manager.measure_compile(Some(&self.held), Some(&id)).await;
                self.held.with(|c| {
                    if let Some(m) = c.milestones.iter_mut().find(|m| m.spec.id == id) {
                        m.evidence.compile_verdict = Some(StoredVerdict {
                            ok: v.ok,
                            ran: v.ran,
                            errors: v.errors,
                            detail: v.detail,
                            receipt: v.receipt,
                            refused: v.refused,
                        });
                    }
                });
                manager.persist(&self.held, false)?.into()
            }
            "ticket" => {
                // The player run of part 3 fails, with or without a receipt.
                let receipt = arg(1).as_str().cloned();
                let player: super::super::manager::RunPlayer = Rc::new(move |_, _, _, _| {
                    let failure = PlayerFailure {
                        error: AppError::new("unity_run_player failed"),
                        receipt: receipt.clone(),
                    };
                    Box::pin(async move { Err(failure) })
                });
                let id = self.milestone(&Value::Null).spec.id;
                // Through part 3's own entry, so its binding and its work are what is converted.
                let binding = part3_calls::TicketBinding {
                    kind: EvidenceKind::Playthrough,
                    medium: EvidenceMedium::Player,
                    target: None,
                    artifact_path: None,
                    requested_sessions: Some(RequestedSessions::List(vec![1.0])),
                };
                let decided = Rc::new(RefCell::new(None));
                let seen = decided.clone();
                let root = self.project.clone();
                let ran = manager
                    .call_under_ticket(
                        Some(&self.held),
                        Some(&id),
                        binding,
                        Box::new(move |_| {
                            Box::pin(async move {
                                player(root, JsString::new(), None, None).await?;
                                Ok(((), None))
                            })
                        }),
                        Box::new(move |d| *seen.borrow_mut() = Some(d)),
                    )
                    .await;
                let decision = decided.borrow_mut().take();
                let (admitted, refusal) = match decision {
                    Some(EvidenceDecision::Refused { refusal, .. }) => {
                        (Value::from(false), Value::from(refusal.as_str()))
                    }
                    Some(EvidenceDecision::Admitted { .. }) => (true.into(), Value::Null),
                    None => (Value::Null, Value::Null),
                };
                object([
                    (
                        "thrown",
                        ran.err().map_or(Value::Null, |e| e.message().into()),
                    ),
                    ("admitted", admitted),
                    ("refusal", refusal),
                ])
            }
            "persist" => manager.persist(&self.held, false)?.into(),
            "designDoc" => {
                let id = maybe(1).unwrap_or_else(|| self.campaign_id.clone());
                let doc = manager.design_doc_of(&id)?;
                fields(vec![
                    ("text", doc.text.map(Value::from)),
                    ("path", doc.path.map(Value::from)),
                ])
            }
            "drift" => or_null(manager.gdd_drift_of(&self.held)?),
            "amend" => {
                let out = manager.amend_approved_gdd(&self.campaign_id)?;
                self.reload();
                out.map_or(Value::Null, |a| {
                    fields(vec![
                        ("hash", Some(a.hash.into())),
                        ("note", a.note.map(Value::from)),
                    ])
                })
            }
            "newest" => {
                let since = maybe(1)
                    .map(|at| self.world.base + at.trim_start_matches('@').parse::<f64>().unwrap());
                or_null(manager.find_newest_gdd_path(since)?)
            }
            "named" => {
                let named = word(1).replace("<root>", &self.project);
                match manager.read_named_gdd(&named)? {
                    NamedGdd::Read { text, path, source } => object([
                        ("text", text.into()),
                        ("path", path.into()),
                        ("source", source.into()),
                    ]),
                    NamedGdd::Refusal(refusal) => object([("refusal", refusal.into())]),
                }
            }
            "supplied" => or_null(manager.persist_supplied_gdd(
                &arg(1).as_str().cloned().unwrap_or_default(),
                &word(2),
                arg(3).as_bool(),
            )?),
            "drafted" => or_null(manager.drafted_gdd_path(
                maybe(1).as_deref(),
                &arg(2).as_str().cloned().unwrap_or_default(),
            )?),
            "history" => {
                manager.record_campaign_history(&self.held)?;
                Value::Null
            }
            "file" => {
                put(&self.project, &word(1), &arg(2), self.world.base);
                Value::Null
            }
            "remove" => {
                let path = Path::new(&self.project).join(word(1));
                if path.is_dir() {
                    std::fs::remove_dir_all(path).unwrap();
                } else {
                    let _ = std::fs::remove_file(path);
                }
                Value::Null
            }
            "sql" => {
                self.side.exec(&word(1));
                Value::Null
            }
            other => panic!("unknown step {other}"),
        })
    }

    fn observed(&self, result: Value) -> Value {
        let campaigns = format!("{}/campaigns.db", self.root);
        let one = |v: Value| match v.as_array() {
            Some(all) => all.first().cloned().unwrap_or(Value::Undefined),
            None => v,
        };
        object([
            ("result", result),
            ("log", Value::Array(self.world.log.borrow().clone())),
            (
                "row",
                one(rows(&self.db, &campaigns, "SELECT * FROM campaigns")),
            ),
            (
                "packages",
                rows(
                    &self.db,
                    &format!("{}/.strada/delivery-packages.db", self.project),
                    "SELECT * FROM delivery_packages ORDER BY rowid",
                ),
            ),
            (
                "ledger",
                rows(
                    &self.db,
                    &format!("{}/.strada/campaign-evidence.db", self.project),
                    "SELECT * FROM campaign_evidence_runs ORDER BY rowid",
                ),
            ),
            (
                "assumed",
                rows(
                    &self.db,
                    &campaigns,
                    "SELECT * FROM campaign_assumptions ORDER BY rowid",
                ),
            ),
        ])
    }
}

js_regex!(ISO, r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "g");
js_regex!(DIGITS, r"\d+", "g");
js_regex!(DOCUMENT, r#"document_sha256\\?":\\?"([0-9a-f]{64})"#, "g");

fn replaced(units: &[u16], from: &str, to: &str) -> Vec<u16> {
    let from: Vec<u16> = from.encode_utf16().collect();
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        if units[i..].starts_with(&from) {
            out.extend(to.encode_utf16());
            i += from.len();
        } else {
            out.push(units[i]);
            i += 1;
        }
    }
    out
}

/// Times as offsets from the start; hashes that hold this run's times by name.
fn masked(value: &Value, base: f64, project: &str, hashes: &[(String, String)]) -> Value {
    let near = |n: f64| (n - base).abs() < 1e9;
    match value {
        Value::Number(n) if near(*n) => format!("@{}", number::number_to_string(n - base)).into(),
        Value::String(s) => {
            // In UTF-16 units: a text cut through a surrogate pair stays as it is.
            let mut units = s.units().to_vec();
            if units.len() > 100_000 {
                units = replaced(&units, &big(), "<big>");
            }
            units = replaced(&units, &project.replace('\\', r"\\"), "<root>");
            units = replaced(&units, project, "<root>");
            for (hash, name) in hashes {
                units = replaced(&units, hash, name);
            }
            let units = ISO
                .sub_fn(&units, &mut |found, input| {
                    let at = found.group(input, 0).unwrap_or_default();
                    let ms = date::parse(&String::from_utf16_lossy(at));
                    if near(ms) {
                        let offset = number::number_to_string(ms - base);
                        format!("<iso@{offset}>").encode_utf16().collect()
                    } else {
                        at.to_vec()
                    }
                })
                .unwrap();
            let units = DIGITS
                .sub_fn(&units, &mut |found, input| {
                    let digits = found.group(input, 0).unwrap_or_default();
                    let n: f64 = String::from_utf16_lossy(digits).parse().unwrap();
                    if digits.len() == 13 && near(n) {
                        let offset = number::number_to_string(n - base);
                        format!("@{offset}").encode_utf16().collect()
                    } else {
                        digits.to_vec()
                    }
                })
                .unwrap();
            Value::from(JsString::from_units(units))
        }
        Value::Array(all) => Value::Array(
            all.iter()
                .map(|v| masked(v, base, project, hashes))
                .collect(),
        ),
        Value::Object(all) => Value::Object(
            all.iter()
                .map(|(k, v)| (k.clone(), masked(v, base, project, hashes)))
                .collect(),
        ),
        other => other.clone(),
    }
}

async fn play(scenario: Value) -> Value {
    // A git probe waits for its child under a timer, which a virtual clock would run out at once.
    let real = flag(
        &get(&scenario, "options").cloned().unwrap_or_default(),
        "realParts",
    ) == Some(true);
    if !real {
        sb_rt::use_virtual_time();
    }
    let base = sb_rt::date_now().floor();
    let dir = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let project = sb_js::path::join(&[&root, "project"]);
    std::fs::create_dir_all(&project).unwrap();
    if let Some(files) = get(&scenario, "files").and_then(Value::as_object) {
        for (path, spec) in files.iter() {
            put(&project, &path.to_string_lossy(), spec, base);
        }
    }
    let commits = array(get(&scenario, "git"));
    for commit in &commits {
        let files = get(commit, "files").and_then(Value::as_object).unwrap();
        let mut names = Vec::new();
        for (path, spec) in files.iter() {
            put(&project, &path.to_string_lossy(), spec, base);
            names.push(path.to_string_lossy());
        }
        let at = base + num(commit, "at").unwrap();
        let date = format!("{} +0000", (at / 1000.0).floor() as i64);
        if !Path::new(&project).join(".git").exists() {
            git(&project, &["init", "-q"], None);
        }
        let mut add = vec!["add"];
        add.extend(names.iter().map(String::as_str));
        git(&project, &add, Some(&date));
        let message = plain(commit, "message").unwrap();
        git(&project, &["commit", "-q", "-m", &message], Some(&date));
    }

    let db = Db::spawn().unwrap();
    let db_path = format!("{root}/campaigns.db");
    let storage = Rc::new(
        CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap(),
    );
    let side = Side {
        db: db.clone(),
        handle: db.open(&db_path).unwrap(),
    };
    let row = get(&scenario, "row").unwrap();
    insert(&side, "campaigns", row, &project, base);
    for row in array(get(&scenario, "assumptionRows")) {
        insert(&side, "campaign_assumptions", &row, &project, base);
    }
    for row in array(get(&scenario, "acceptanceRows")) {
        insert(&side, "campaign_acceptance", &row, &project, base);
    }
    let campaign_id = plain(row, "id").unwrap();

    let options = get(&scenario, "options")
        .cloned()
        .unwrap_or_else(|| object([]));
    let world = Rc::new(World {
        log: RefCell::default(),
        answers: RefCell::new(
            get(&scenario, "answers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        ),
        parts: get(&options, "parts")
            .cloned()
            .unwrap_or_else(|| object([])),
        base,
        manager: RefCell::default(),
    });
    let runs = Rc::new(Cell::new(0_u32));
    set_run_ids(Some(Box::new(move || {
        runs.set(runs.get() + 1);
        format!("run-{}", runs.get())
    })));
    let tasks = get(&scenario, "tasks")
        .and_then(Value::as_object)
        .map(|all| {
            all.iter()
                .map(|(id, t)| {
                    let at = plain(t, "createdAt").unwrap();
                    let at = at.trim_start_matches('@').parse::<f64>().unwrap();
                    task_of(&id.to_string_lossy(), base + at)
                })
                .collect()
        })
        .unwrap_or_default();
    let messenger_world = world.clone();
    let manager = CampaignManager::new(CampaignManagerOptions {
        storage: storage.clone(),
        planner: Rc::new(Fake(world.clone())),
        implementation_revive_delay_ms: None,
        vision_provider: None,
        task_manager: Rc::new(Tasks { tasks }),
        messenger: Rc::new(move |chat: String, markdown: JsString| {
            messenger_world.log(["tell".into(), chat.into(), markdown.into()]);
            Box::pin(async { Ok(()) })
        }),
        project_root: project.clone(),
        verify_compile: flag(&options, "compile").map(|_| {
            let world = world.clone();
            let verify: super::super::manager::VerifyCompile =
                Rc::new(move |root: String, run_id: Option<String>| {
                    let world = world.clone();
                    Box::pin(async move {
                        world.log(["compile".into(), root.into(), or_null(run_id)]);
                        let said = world.next("compile")?;
                        Ok(said.map_or(
                            CompileVerdict {
                                ok: true,
                                ran: true,
                                ..CompileVerdict::default()
                            },
                            |v| CompileVerdict {
                                ok: flag(&v, "ok").unwrap_or(false),
                                ran: flag(&v, "ran").unwrap_or(false),
                                errors: num(&v, "errors"),
                                detail: text(&v, "detail"),
                                receipt: text(&v, "receipt"),
                                refused: text(&v, "refused"),
                            },
                        ))
                    })
                });
            verify
        }),
        receipts_expected: None,
        build_player: None,
        run_playmode_suite: flag(&options, "suite").map(|_| suite_runner(&world)),
        delivery_resume_delay_ms: None,
        run_player: None,
        device_installer: flag(&options, "installer").map(|_| {
            let installer: Rc<dyn DeviceInstaller> = Rc::new(NoDevice);
            installer
        }),
        attach: None,
        independent_reviewer: flag(&options, "reviewer").map(|_| {
            let world = world.clone();
            let during = strings(get(&options, "duringReview"));
            let db = db.clone();
            let path = db_path.clone();
            let reviewer: super::super::manager::IndependentReviewer =
                Rc::new(move |root: String, prompt: JsString| {
                    let world = world.clone();
                    let during = during.clone();
                    let side = Side {
                        db: db.clone(),
                        handle: db.open(&path).unwrap(),
                    };
                    world.log(["review".into(), root.into(), prompt.into()]);
                    for sql in &during {
                        side.exec(&sql.to_string_lossy());
                    }
                    let said = world.next("review");
                    Box::pin(async move {
                        let v = said?.unwrap_or_else(|| {
                            object([
                                ("ok", true.into()),
                                ("model", "m-1".into()),
                                ("text", "fine".into()),
                                ("ms", 12.0.into()),
                            ])
                        });
                        Ok(SecondOpinion {
                            ok: flag(&v, "ok").unwrap_or(false),
                            model: plain(&v, "model").unwrap_or_default(),
                            text: text(&v, "text").unwrap_or_default(),
                            ms: num(&v, "ms").unwrap_or(0.0),
                            error: text(&v, "error"),
                        })
                    })
                });
            reviewer
        }),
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
        scope_gate_mode: plain(&options, "scopeGate").map(|m| match m.as_str() {
            "on" => ScopeGateMode::On,
            "shadow" => ScopeGateMode::Shadow,
            _ => ScopeGateMode::Off,
        }),
        max_requirement_rows: None,
        health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        env: Default::default(),
        db: db.clone(),
        random: Rc::new(|| 0.5),
    });
    *world.manager.borrow_mut() = Rc::downgrade(&manager);
    manager.set_other_parts(Rc::new(Fake(world.clone())));
    // `realParts`: part 3 answers for itself, over the scenario's own repository.
    if flag(&options, "realParts") != Some(true) {
        manager.set_cam4_parts(Some(Rc::new(Fake(world.clone()))));
    }
    if flag(&options, "history") == Some(true) {
        let world = world.clone();
        manager.set_project_history_recorder(Rc::new(move |input| {
            let owner = input.owner.as_ref().and_then(|o| o.user_id.clone());
            let version = input.version.as_ref().map(|v| {
                fields(vec![
                    (
                        "campaignRevision",
                        v.campaign_revision.clone().map(Value::from),
                    ),
                    ("commitSha", v.commit_sha.clone().map(Value::from)),
                ])
            });
            world.log([
                "history".into(),
                input.kind.as_str().into(),
                input.summary.clone().into(),
                or_null(owner),
                or_null(version),
                or_null(input.payload.clone().map(Value::Object)),
                or_null(input.dedupe_key.clone()),
            ]);
            Ok(None)
        }));
    }
    if let Some(spend) = get(&options, "spend") {
        let spend = CampaignSpend {
            total_usd: num(spend, "totalUsd").unwrap(),
            entries: num(spend, "entries").unwrap(),
        };
        manager.set_campaign_spend_reader(Rc::new(move |_| Ok(Some(spend))));
    }
    let held = CampaignCell::new(manager.storage.get(&campaign_id).unwrap().unwrap());
    let mut run = Run {
        world: world.clone(),
        manager,
        held,
        side,
        db,
        root,
        project: project.clone(),
        campaign_id,
    };
    let mut steps = Vec::new();
    for step in array(get(&scenario, "steps")) {
        world.log.borrow_mut().clear();
        let step = step.as_array().unwrap().to_vec();
        let result = match run.step(&step).await {
            Ok(result) => result,
            Err(error) => object([("thrown", error.message().into())]),
        };
        sb_rt::idle().await;
        steps.push(run.observed(result));
    }
    set_run_ids(None);

    let mut hashes = Vec::new();
    if Path::new(&project).join(".git").exists() {
        let log = git(&project, &["log", "--format=%H"], None);
        for (i, sha) in log.lines().rev().enumerate() {
            hashes.push((sha.to_owned(), format!("<sha{i}>")));
            for n in [12, 10, 8, 7] {
                hashes.push((sha.chars().take(n).collect(), format!("<sha{i}:{n}>")));
            }
        }
    }
    let steps = Value::Array(steps);
    let whole = sb_js::json::stringify(&steps).unwrap();
    let whole: Vec<u16> = whole.encode_utf16().collect();
    for found in DOCUMENT.all(&whole).unwrap() {
        let hash = found.group(&whole, 1).unwrap_or_default();
        hashes.push((String::from_utf16_lossy(hash), "<document>".to_owned()));
    }
    let out = masked(&steps, base, &project, &hashes);
    if !real {
        return out;
    }
    js_regex!(FINGERPRINT, "fp:[0-9a-f]{64}", "g");
    js_regex!(OFFSET, "@-?\\d+(\\.\\d+)?", "g");
    let text = sb_js::json::stringify(&out).unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    let without = OFFSET.sub_fn(&units, &mut |_, _| "@".encode_utf16().collect());
    // The fingerprint of a tree with no git reads each file's ctime: the machine's own.
    let without = FINGERPRINT.sub_fn(&without.unwrap(), &mut |_, _| {
        "fp:<tree>".encode_utf16().collect()
    });
    sb_js::json::parse(&String::from_utf16_lossy(&without.unwrap())).unwrap()
}

/// A committed, clean tree at `revision`, for the cases of `tests_ported.rs`.
pub(super) fn fixed_tree(manager: &Rc<CampaignManager>, revision: &str) {
    let world = Rc::new(World {
        log: RefCell::default(),
        answers: RefCell::default(),
        parts: object([("revisionText", revision.into())]),
        base: 0.0,
        manager: RefCell::new(Rc::downgrade(manager)),
    });
    manager.set_cam4_parts(Some(Rc::new(Fake(world.clone()))));
    manager.set_other_parts(Rc::new(Fake(world)));
}

/// A manager over `project` with no optional collaborator, for the cases of
/// `tests_ported.rs`.
pub(super) fn bare_manager(
    dir: &str,
    project: &str,
    planner: Rc<dyn CampaignPlanning>,
) -> Rc<CampaignManager> {
    let db = Db::spawn().unwrap();
    let storage = Rc::new(
        CampaignStorage::new(
            db.clone(),
            &format!("{dir}/campaigns.db"),
            CampaignStorageOptions::default(),
        )
        .unwrap(),
    );
    CampaignManager::new(CampaignManagerOptions {
        storage,
        planner,
        implementation_revive_delay_ms: None,
        vision_provider: None,
        task_manager: Rc::new(Tasks { tasks: Vec::new() }),
        messenger: Rc::new(|_, _| Box::pin(async { Ok(()) })),
        project_root: project.to_owned(),
        verify_compile: None,
        receipts_expected: None,
        build_player: None,
        run_playmode_suite: None,
        delivery_resume_delay_ms: None,
        run_player: None,
        device_installer: None,
        attach: None,
        independent_reviewer: None,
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
        max_requirement_rows: None,
        health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        env: Default::default(),
        db,
        random: Rc::new(|| 0.5),
    })
}

fn run(case: &Case) -> Outcome {
    let scenario = case.input.clone();
    let out = sb_rt::run(play(scenario)).unwrap();
    // `CAM5_DUMP=<dir>` writes what this run gave, to compare by hand.
    if let Ok(dir) = std::env::var("CAM5_DUMP") {
        let file = format!(
            "{dir}/{}.json",
            case.name.replace(['/', ' ', ':', ','], "_")
        );
        std::fs::write(file, sb_js::json::stringify(&out).unwrap()).unwrap();
    }
    Outcome::Ok(out)
}

#[test]
fn part_four_does_as_the_original() {
    // Part 3's git probes inherit this process's environment, and the recording was made with no
    // global or system git config: run once more in a child that has neither.
    if std::env::var("GIT_CONFIG_GLOBAL").as_deref() != Ok("/dev/null") {
        let name = "campaign::campaign_manager::delivery::tests::part_four_does_as_the_original";
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        return;
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM5/part4.json");
    assert_replay(&path, run);
}
