//! What the ported suites of this folder share: the fake task manager, the fake planner, the
//! vision fake and the helpers that write what a sprint leaves behind. The fixtures that put them
//! together (`H`, `Fx`, `Harness`, `Rig`) differ as the original files' `beforeEach` blocks do and
//! stay with their suites (`tests_camt1_support.rs` to `tests_camt4/mod.rs`).
//!
//! `FakeTasks` and `FakePlanner` are the ports of `campaign-manager.test.ts`'s own fakes. What the
//! other original files' mocks do differently is an explicit choice (`FakeTasks::stub`,
//! `FakePlanner::probe`).

#![allow(clippy::unwrap_used)]

mod planner;
mod tasks;

pub(crate) use planner::*;
pub(crate) use tasks::*;

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_sqlite::Db;

use super::commands::CampaignContext;
use super::scope_service::CompileVerdict;
use super::{CampaignManagerOptions, CampaignMessenger};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;

pub(crate) const HOUR: f64 = 60.0 * 60_000.0;

// ---------------------------------------------------------------- the manager's options

/// What every fixture hands a manager; each adds its own collaborators over [`bare_options`].
pub(crate) struct Surroundings {
    pub(crate) storage: Rc<CampaignStorage>,
    pub(crate) planner: Rc<FakePlanner>,
    pub(crate) task_manager: Rc<FakeTasks>,
    pub(crate) messenger: CampaignMessenger,
    pub(crate) project_root: String,
    pub(crate) health: ProviderHealthRegistry,
    pub(crate) env: Env,
    pub(crate) db: Db,
    pub(crate) random: Rc<dyn Fn() -> f64>,
}

/// Options with no optional collaborator and every limit the manager's own.
pub(crate) fn bare_options(s: Surroundings) -> CampaignManagerOptions {
    CampaignManagerOptions {
        storage: s.storage,
        planner: s.planner,
        task_manager: s.task_manager,
        messenger: s.messenger,
        project_root: s.project_root,
        health: s.health,
        env: s.env,
        db: s.db,
        random: s.random,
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

// ---------------------------------------------------------------- values

pub(crate) fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub(crate) fn now_ms() -> f64 {
    sb_rt::date_now()
}

pub(crate) fn iso(at: f64) -> String {
    sb_js::date::to_iso_string(at).unwrap()
}

pub(crate) fn iso_now() -> String {
    iso(now_ms())
}

/// `JSON.parse` of a literal of a case.
pub(crate) fn json(text: &str) -> Value {
    sb_js::json::parse_js(&text.into()).unwrap()
}

/// An object of a JSON literal.
pub(crate) fn object_of(text: &str) -> Object {
    json(text).as_object().cloned().expect("an object")
}

/// The members of an object of a JSON literal, to be laid over another.
pub(crate) fn extra(text: &str) -> Vec<(String, Value)> {
    object_of(text)
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect()
}

// ---------------------------------------------------------------- files

/// `mkdirSync(dirname)` and `writeFileSync`.
pub(crate) fn write(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
    let path = path.as_ref();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// `utimesSync(path, at, at)` with a time in epoch milliseconds.
pub(crate) fn set_mtime(path: impl AsRef<Path>, at_ms: f64) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_micros((at_ms * 1000.0) as u64);
    let file = std::fs::File::options()
        .write(true)
        .open(path.as_ref())
        .unwrap();
    file.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at))
        .unwrap();
}

/// `git -C root args`: the output, and a panic on failure.
pub(crate) fn git(root: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// ---------------------------------------------------------------- waiting

/// `vi.waitFor`: looks at the state every `every_ms` until it holds. The limit is long, for a
/// loaded machine.
pub(crate) async fn wait_until(every_ms: f64, what: &str, mut holds: impl FnMut() -> bool) {
    let started = Instant::now();
    while !holds() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "waited a minute for: {what}"
        );
        sb_rt::sleep(every_ms).await;
    }
}

/// `await new Promise((r) => setTimeout(r, ms))`.
pub(crate) async fn sleep(ms: f64) {
    sb_rt::sleep(ms).await;
}

// ---------------------------------------------------------------- the manager's surroundings

pub(crate) fn open_storage(db: &Db, path: &str) -> Rc<CampaignStorage> {
    Rc::new(CampaignStorage::new(db.clone(), path, CampaignStorageOptions::default()).unwrap())
}

/// The `ctx` of a case: the CLI's user `u1`.
pub(crate) fn ctx(chat_id: &str) -> CampaignContext {
    CampaignContext {
        chat_id: chat_id.to_owned(),
        channel_type: "cli".into(),
        user_id: "u1".into(),
        conversation_id: None,
    }
}

/// A task row with nothing but its identity and status.
pub(crate) fn blank_task(id: &str, chat_id: &str, status: TaskStatus) -> Task {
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
        status,
        prompt: JsString::new(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: f64::NAN,
        updated_at: f64::NAN,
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

/// `{ ok, ran }` and what else a case adds.
pub(crate) fn compile(ok: bool, ran: bool) -> CompileVerdict {
    CompileVerdict {
        ok,
        ran,
        receipt: None,
        errors: None,
        detail: None,
        refused: None,
    }
}

/// `buildVerdict` of `beforeEach`: a real artifact.
pub(crate) fn green_build() -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: true,
        ok: Some(true),
        target: Some("StandaloneOSX".into()),
        artifact_path: Some("/tmp/Builds/StandaloneOSX/Game.app".into()),
        size_bytes: Some(88_000_000.0),
        duration_ms: Some(120_000.0),
        scenes: Some(2.0),
        ..PlayerBuildEvidence::default()
    }
}

/// The vision provider of `beforeEach`: what `visionChat` answers, or the empty text.
#[derive(Default)]
pub(crate) struct FakeVision {
    pub(crate) chat: Option<Rc<dyn Fn() -> Result<String, AppError>>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for FakeVision {
    fn name(&self) -> String {
        "vision".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            vision: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let text = match &self.chat {
            Some(chat) => chat()?,
            None => String::new(),
        };
        Ok(ProviderResponse {
            text: js(&text),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

// ---------------------------------------------------------------- what a sprint leaves behind

/// `runRecordOnSettle` of `beforeEach`.
pub(crate) const GREEN_RECORD: &str =
    r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true}"#;

const RED_REASONS: &str = r#"["session 1 never ended after 60 actions (phases seen: Playing)"]"#;

fn verdict_file(path: &str, ok: bool, record: &str, perf: Option<&str>, over: &[(String, Value)]) {
    let reasons = if ok { "[]" } else { RED_REASONS };
    let perf = perf.map_or_else(String::new, |p| format!(r#""perf":{p},"#));
    let mut body = object_of(&format!(
        r#"{{"ok":{ok},"reasons":{reasons},"record":{record},"frames":{{"count":5,"flat":0,"maxMotionShare":0.3}},{perf}"measuredAt":"{}"}}"#,
        iso_now()
    ));
    for (key, value) in over {
        body.insert(key.as_str(), value.clone());
    }
    write(path, sb_js::json::stringify(&Value::Object(body)).unwrap());
}

pub(crate) fn playthrough_path(root: &str) -> String {
    format!("{root}/Recordings/playthrough/playthrough-verdict.json")
}

/// `writePlaythroughVerdict(ok, extra)`; the path.
pub(crate) fn write_playthrough_verdict(root: &str, ok: bool, over: &[(String, Value)]) -> String {
    let path = playthrough_path(root);
    let outcome = if ok { "Won" } else { "None" };
    let record = format!(
        r#"{{"scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{outcome}","reachedOutcome":{ok}}}"#
    );
    verdict_file(&path, ok, &record, None, over);
    path
}

/// `writePlayerVerdict(ok, extra, root)`.
pub(crate) fn write_player_verdict(root: &str, ok: bool, over: &[(String, Value)]) {
    let outcome = if ok { "Won" } else { "None" };
    let record = format!(
        r#"{{"medium":"player","scene":"Entry","session":1,"autoStarted":false,"actions":12,"outcome":"{outcome}","reachedOutcome":{ok}}}"#
    );
    let perf = r#"{"medium":"player","bootSeconds":1.1,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}"#;
    verdict_file(
        &format!("{root}/Recordings/player-playthrough/playthrough-verdict.json"),
        ok,
        &record,
        Some(perf),
        over,
    );
}

/// The NUnit record as `onTaskCompleted` and `suiteRunner` write it: `measuredAt` now unless the
/// record names one, and a `measuredAt` of `null` leaves the record without a stamp.
pub(crate) fn write_run_record(root: &str, said: &Object, run_id: Option<&str>) {
    let mut record = Object::default();
    record.insert("measuredAt", Value::from(iso_now().as_str()));
    for (key, value) in said.iter() {
        record.insert(key.to_string_lossy(), value.clone());
    }
    if let Some(run_id) = run_id {
        record.insert("runId", Value::from(run_id));
    }
    if matches!(record.get("measuredAt"), Some(Value::Null)) {
        record.remove("measuredAt");
    }
    write(
        format!("{root}/Recordings/tests/playmode-last.json"),
        sb_js::json::stringify(&Value::Object(record)).unwrap(),
    );
}

/// The parts of a milestone literal that a case does not name.
pub(super) fn blank_milestone() -> sb_acceptance::campaign::model::CampaignMilestone {
    sb_acceptance::campaign::model::CampaignMilestone {
        spec: Default::default(),
        status: sb_acceptance::campaign::model::MilestoneStatus::Pending,
        evidence: Default::default(),
        budgets: Default::default(),
        stored: Default::default(),
    }
}
