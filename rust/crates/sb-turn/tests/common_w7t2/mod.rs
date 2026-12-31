//! The world of `W7-TURN2/handlers.ts`: the same data, the same recording collaborators. The
//! driver and the held-out replay read it.
#![allow(dead_code, clippy::unwrap_used, clippy::type_complexity)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Once;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::tasks::types::{TaskProgressSignal, TaskProgressUpdate};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_log::{LogEntry, get_log_ring_buffer};
use sb_session::agents::message::{Message, object};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::*;
use sb_turn::agents::orchestrator_intervention_pipeline::{InterventionError, WorkerRunCollector};
use sb_turn::agents::orchestrator_loop_shared::{
    BuildPhaseOutcomeTelemetryParams, RecordPhaseOutcomeParams, tool_call_value,
};
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_verify::agents::autonomy::control_loop_tracker::{
    ControlLoopConfig, ControlLoopGateEvent, ControlLoopGateKind, ControlLoopTracker,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecision;
use sb_verify::agents::autonomy::visibility_review::{
    VisibilityReviewDecision, VisibilityReviewDecisionKind,
};

pub fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn opt_s(v: Option<&JsString>) -> Value {
    v.map_or(Value::Undefined, |t| Value::String(t.clone()))
}

fn opt_n(v: Option<f64>) -> Value {
    v.map_or(Value::Undefined, Value::Number)
}

fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter(|(_, v)| !matches!(v, Value::Undefined))
            .collect::<Object>(),
    )
}

fn text(v: &Value, key: &str) -> Option<JsString> {
    v.get(key).and_then(Value::as_str).cloned()
}

fn lossy(v: &Value, key: &str) -> Option<String> {
    text(v, key).map(|t| t.to_string_lossy())
}

fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_number)
}

fn truthy(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn items<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    match v.get(key) {
        Some(Value::Array(a)) => a.iter().collect(),
        _ => Vec::new(),
    }
}

fn level_name(e: &LogEntry) -> String {
    format!(
        "{}|{}|{}",
        e.level.name(),
        e.message.to_string_lossy(),
        json(&Value::Object(e.meta.clone().unwrap_or_default()))
    )
}

/// The played game that drew nothing, as the recording lays it out.
pub const KILN: [(&str, &str); 7] = [
    (
        "Assets/Modules/KilnModule/Scripts/KilnModuleConfig.cs",
        "public class KilnModuleConfig : ModuleConfig {}",
    ),
    (
        "Assets/Modules/KilnModule/Scripts/Game.Modules.Kiln.asmdef",
        "{\"name\":\"Game.Modules.Kiln\"}",
    ),
    (
        "Assets/Modules/KilnModule/Scripts/KilnModuleConfig.asset",
        "%YAML 1.1",
    ),
    (
        "Assets/Modules/KilnModule/Tests/Runtime/Game.Modules.Kiln.Tests.asmdef",
        "{\"name\":\"Game.Modules.Kiln.Tests\"}",
    ),
    (
        "Assets/Modules/KilnModule/Tests/Runtime/KilnTests.cs",
        "[Test] public void Fires() {}",
    ),
    (
        "Assets/Scenes/Main.unity",
        "  _gameConfig: {fileID: 11400000, guid: abc}",
    ),
    ("Assets/Art/glaze.png", "glaze"),
];

/// Writes the kiln project under `root`, every file newer than any run that looks at it.
pub fn lay_out_kiln(root: &std::path::Path) {
    let frames = (0..8).map(|i| (format!("Recordings/frame_0000{i}.png"), "same"));
    let newer = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_900_000_000);
    for (rel, body) in KILN
        .iter()
        .map(|(p, b)| ((*p).to_owned(), *b))
        .chain(frames)
    {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(newer)
            .unwrap();
    }
}

/// FNV-1a over UTF-16 units, as the recording hashes a provider's texts.
fn fnv(units: &[u16]) -> f64 {
    let hash = units.iter().fold(0x811c_9dc5_u32, |h, &u| {
        (h ^ u32::from(u)).wrapping_mul(0x0100_0193)
    });
    f64::from(hash)
}

pub fn start_logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let path = std::env::temp_dir().join("sb-turn-w7t2.log");
        let _ = sb_log::create_logger("debug", &path.to_string_lossy());
    });
}

/// The trace: every collaborator call, stamped with the turn it came on, the log lines before it.
pub struct Trace {
    lines: RefCell<Vec<String>>,
    pub ticks: Cell<u32>,
    pub stamps: bool,
    pub project: String,
    pub kiln: String,
    marks: Cell<u32>,
}

impl Trace {
    pub fn new(project: String, kiln: String, stamps: bool) -> Rc<Self> {
        let trace = Rc::new(Self {
            lines: RefCell::default(),
            marks: Cell::new(0),
            kiln,
            ticks: Cell::new(0),
            stamps,
            project,
        });
        trace.logs();
        trace
    }

    /// The log lines since the last call. A mark written after them says where the next call
    /// starts: under the frozen clock two entries can be equal in every part.
    pub fn logs(&self) -> Vec<String> {
        let all = get_log_ring_buffer();
        let mark = format!("trace mark {}", self.marks.get());
        let from = all
            .iter()
            .rposition(|e| e.message == *mark.as_str())
            .map_or(0, |i| i + 1);
        let fresh = all[from..]
            .iter()
            .filter(|e| !e.message.to_string_lossy().starts_with("trace mark "))
            .map(level_name)
            .collect();
        self.marks.set(self.marks.get() + 1);
        let next = format!("trace mark {}", self.marks.get());
        let _ = sb_log::get_logger_safe().debug(next.as_str(), None);
        fresh
    }

    pub fn mask(&self, line: &str) -> String {
        let line = sb_replay::mask_root(line, &self.project, "<root>");
        sb_replay::mask_root(&line, &self.kiln, "<kiln>")
    }

    pub fn push(&self, line: &str) {
        for entry in self.logs() {
            let entry = self.mask(&format!("log {entry}"));
            self.lines.borrow_mut().push(entry);
        }
        let stamp = if self.stamps {
            self.ticks.get().to_string()
        } else {
            "-".to_owned()
        };
        self.lines
            .borrow_mut()
            .push(format!("{stamp} {}", self.mask(line)));
    }

    pub fn raw(&self, line: &str) {
        self.lines.borrow_mut().push(self.mask(line));
    }

    pub fn take(&self) -> Value {
        list(self.lines.borrow().iter().map(|l| s(l.as_str())))
    }
}

/// The scripted world's collaborators.
pub struct World {
    pub spec: Value,
    pub trace: Rc<Trace>,
    replies: RefCell<Vec<JsString>>,
    uuids: Cell<u32>,
    failures: Cell<u32>,
}

impl World {
    pub fn new(spec: Value, trace: Rc<Trace>) -> Rc<Self> {
        let replies = items(&spec, "replies")
            .into_iter()
            .filter_map(|v| v.as_str().cloned())
            .collect();
        Rc::new(Self {
            spec,
            trace,
            replies: RefCell::new(replies),
            uuids: Cell::new(0),
            failures: Cell::new(0),
        })
    }

    fn thrown(&self, who: &str) -> Result<(), AppError> {
        if lossy(&self.spec, "fail").as_deref() != Some(who) {
            return Ok(());
        }
        // `failAt` lets the first calls through.
        self.failures.set(self.failures.get() + 1);
        if f64::from(self.failures.get()) > number(&self.spec, "failAt").unwrap_or(0.0) {
            return Err(AppError::new(format!("{who} broke")));
        }
        Ok(())
    }
}

struct Scripted(Rc<World>);

/// The world's scripted provider, for a driver that builds its own strategy (W7-ENG2).
pub fn provider_of(world: &Rc<World>) -> Rc<dyn IAIProvider> {
    Rc::new(Scripted(Rc::clone(world)))
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        "scripted".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let reply = {
            let mut replies = self.0.replies.borrow_mut();
            if replies.is_empty() {
                JsString::from("{}")
            } else {
                replies.remove(0)
            }
        };
        let head = system_prompt.units();
        let head = JsString::from_units(head[..head.len().min(60)].to_vec());
        let system_hash = fnv(system_prompt.units());
        let shapes = messages.iter().map(|m| {
            let (role, len, hash) = match m {
                ConversationMessage::User(u) => match &u.content {
                    UserContent::Text(t) => ("user", t.units().len(), fnv(t.units())),
                    UserContent::Blocks(_) => panic!("no recorded world sends blocks"),
                },
                ConversationMessage::Assistant(a) => {
                    let units = a.content.units();
                    ("assistant", units.len(), fnv(units))
                }
            };
            list([s(role), Value::Number(len as f64), Value::Number(hash)])
        });
        self.0.trace.push(&format!(
            "chat {}",
            json(&list([
                Value::String(head),
                Value::Number(system_hash),
                list(shapes),
                Value::Number(tools.len() as f64)
            ]))
        ));
        if reply == *"THROW" {
            return Err(AppError::new("provider broke"));
        }
        Ok(ProviderResponse {
            text: reply,
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 3.0,
                output_tokens: 2.0,
                total_tokens: 5.0,
                ..TokenUsage::default()
            }),
            served_by: self.0.spec.get("served").map(|v| ProviderServedBy {
                provider: lossy(v, "provider").unwrap_or_default(),
                model: lossy(v, "model"),
            }),
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        unreachable!()
    }
    fn source_root(&self) -> String {
        unreachable!()
    }
    fn lease_root(&self) -> String {
        unreachable!()
    }
    fn path(&self) -> String {
        unreachable!()
    }
    fn label(&self) -> Option<String> {
        unreachable!()
    }
    fn worker_id(&self) -> Option<String> {
        unreachable!()
    }
    fn created_at(&self) -> f64 {
        unreachable!()
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        unreachable!()
    }
    async fn release(&self) -> Result<(), AppError> {
        unreachable!()
    }
}

fn assignment(world: &Rc<World>, role: SupervisorRole, name: &str) -> SupervisorAssignment {
    SupervisorAssignment {
        role,
        provider_name: format!("p-{name}"),
        model_id: Some(format!("m-{name}")),
        provider: Rc::new(Scripted(Rc::clone(world))),
        reason: "because".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

fn classification(v: Option<&Value>) -> TaskClassification {
    let default = TaskClassification {
        r#type: TaskType::CodeGeneration,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    };
    let Some(v) = v else {
        return default;
    };
    TaskClassification {
        r#type: match lossy(v, "type").as_deref() {
            Some("conversational") => TaskType::Conversational,
            Some("simple-question") => TaskType::SimpleQuestion,
            Some("analysis") => TaskType::Analysis,
            Some("planning") => TaskType::Planning,
            Some("debugging") => TaskType::Debugging,
            _ => TaskType::CodeGeneration,
        },
        complexity: match lossy(v, "complexity").as_deref() {
            Some("trivial") => TaskComplexity::Trivial,
            Some("simple") => TaskComplexity::Simple,
            Some("complex") => TaskComplexity::Complex,
            _ => TaskComplexity::Moderate,
        },
        criticality: match lossy(v, "criticality").as_deref() {
            Some("low") => TaskCriticality::Low,
            _ => TaskCriticality::Medium,
        },
    }
}

fn clarification_context() -> ClarificationContext {
    let mut metadata = HashMap::new();
    metadata.insert("file_read".to_owned(), Some(true));
    ClarificationContext {
        interaction_config: InteractionConfig {
            mode: InteractionMode::SilentFirst,
            heartbeat_after_ms: 1000.0,
            heartbeat_interval_ms: 1000.0,
            escalation_policy: EscalationPolicy::HardBlockersOnly,
        },
        tool_metadata_by_name: Rc::new(metadata),
    }
}

/// The signal and its `userSummary` mark.
fn signed(mark: &str, mut signal: TaskProgressSignal) -> TaskProgressSignal {
    let mut summary: Vec<u16> = mark.encode_utf16().collect();
    summary.extend_from_slice(signal.message.units());
    signal.user_summary = Some(JsString::from_units(summary));
    signal
}

fn language_value(language: Option<ProgressLanguage>) -> Value {
    language.map_or(Value::Null, |l| {
        s(match l {
            ProgressLanguage::Tr => "tr",
            ProgressLanguage::De => "de",
            _ => "en",
        })
    })
}

fn telemetry_value(t: Option<&PhaseOutcomeTelemetry>) -> Value {
    t.map_or(Value::Undefined, |t| {
        obj([
            (
                "verifierDecision",
                t.verifier_decision
                    .map_or(Value::Undefined, |d| s(d.as_str())),
            ),
            ("retryCount", opt_n(t.retry_count)),
            (
                "failureFingerprint",
                t.failure_fingerprint.as_deref().map_or(Value::Undefined, s),
            ),
            ("inputTokens", opt_n(t.input_tokens)),
        ])
    })
}

impl InterventionDeps for World {
    fn tools_root(
        &self,
    ) -> Option<sb_verify::agents::autonomy::verifier_pipeline_unverifiable::ToolsRoot> {
        None
    }

    fn get_reviewer_assignment(
        &self,
        identity_key: &str,
        strategy: Option<&SupervisorExecutionStrategy>,
    ) -> Result<SupervisorAssignment, AppError> {
        self.trace
            .push(&format!("getReviewerAssignment {identity_key}"));
        self.thrown("reviewer")?;
        strategy
            .map(|s| s.reviewer.clone())
            .ok_or_else(|| AppError::new("no strategy"))
    }

    fn classify_task(&self, prompt: &JsString) -> Result<TaskClassification, AppError> {
        self.trace
            .push(&format!("classifyTask {}", json(&s(prompt.clone()))));
        Ok(classification(None))
    }

    fn build_supervisor_role_prompt(
        &self,
        _strategy: &SupervisorExecutionStrategy,
        assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        self.thrown("role")?;
        Ok(format!("role:{}", assignment.role.as_str()).as_str().into())
    }

    fn system_prompt(&self) -> JsString {
        "SYSTEM".into()
    }

    fn project_path(&self) -> Option<String> {
        None
    }

    fn clarification_context(&self) -> ClarificationContext {
        clarification_context()
    }

    fn strip_internal_decision_markers(&self, input: &JsString) -> JsString {
        let mut re = sb_js::jsre::RegExp::from_str(r"\*\*[A-Z_]+\*\*", "g").unwrap();
        let empty: Vec<u16> = Vec::new();
        let stripped = sb_js::jsre::replace(input.units(), &mut re, &empty);
        JsString::from_units(sb_js::trim_units(&stripped).to_vec())
    }

    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        self.trace.push(&format!(
            "requirePlanReview {}",
            json(&list([
                s(chat_id),
                s(reason),
                s(plan_text.clone()),
                s(requested_by)
            ]))
        ));
        self.thrown("plan")
    }

    fn is_autonomous_active(&self, chat_id: &str) -> Result<bool, AppError> {
        self.trace.push(&format!("isAutonomousActive {chat_id}"));
        self.thrown("autonomous")?;
        Ok(truthy(&self.spec, "autonomous"))
    }

    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        let mut out: Vec<u16> = "PLAN:\n".encode_utf16().collect();
        out.extend_from_slice(draft.units());
        JsString::from_units(out)
    }

    fn record_execution_trace(&self, record: &ExecutionTraceRecord<'_>) -> Result<(), AppError> {
        self.trace.push(&format!(
            "trace {}",
            json(&list([
                s(record.phase),
                s(record.source),
                s(record.assignment.role.as_str())
            ]))
        ));
        self.thrown("trace")
    }

    fn record_auxiliary_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        _handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.trace.push(&format!(
            "usage {}",
            json(&list([
                s(provider_name),
                usage.map_or(Value::Undefined, |u| Value::Number(u.total_tokens)),
                model_id.map_or(Value::Undefined, s),
            ]))
        ));
        self.thrown("usage")
    }

    fn record_phase_outcome(&self, params: &PhaseOutcomeCallParams<'_>) -> Result<(), AppError> {
        self.trace.push(&format!(
            "outcome {}",
            json(&list([
                s(params.phase),
                s(params.source),
                s(params.status.as_str()),
                s(params.reason.clone()),
                telemetry_value(params.telemetry.as_ref()),
            ]))
        ));
        self.thrown("outcome")
    }

    fn build_phase_outcome_telemetry(
        &self,
        params: &PhaseTelemetryRequest<'_>,
    ) -> Result<Option<PhaseOutcomeTelemetry>, AppError> {
        self.thrown("depsTelemetry")?;
        Ok(Some(PhaseOutcomeTelemetry {
            verifier_decision: params.verifier_decision,
            ..PhaseOutcomeTelemetry::default()
        }))
    }

    fn record_runtime_artifact_evaluation(
        &self,
        params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError> {
        self.trace.push(&format!(
            "artifact {}",
            json(&list([
                params.task_run_id.as_deref().map_or(Value::Undefined, s),
                s(params.decision),
                s(params.summary.clone()),
                opt_s(params.failure_reason.as_ref()),
            ]))
        ));
        self.thrown("artifact")
    }

    fn get_task_run_id(&self) -> Option<String> {
        Some("run-1".to_owned())
    }

    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        self.synthesize(params)
    }

    fn run_visibility_review(
        &self,
        params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        self.trace.push(&format!(
            "visibilityReview {}",
            json(&list([
                s(params.draft.clone()),
                Value::Bool(params.can_inspect_locally)
            ]))
        ));
        let thrown = self.thrown("visibility");
        let decision = self
            .spec
            .get("visibility")
            .map(|v| VisibilityReviewDecision {
                decision: match lossy(v, "decision").as_deref() {
                    Some("allow") => Some(VisibilityReviewDecisionKind::Allow),
                    Some("internal_continue") => {
                        Some(VisibilityReviewDecisionKind::InternalContinue)
                    }
                    _ => None,
                },
                reason: text(v, "reason"),
                recommended_next_action: None,
            });
        Box::pin(async move {
            thrown?;
            Ok(VisibilityReviewResult {
                decision,
                usage: None,
            })
        })
    }

    fn execute_tool_calls(
        &self,
        chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        let mode = options.mode.map_or(Value::Undefined, |m| {
            s(match m {
                ToolExecutionMode::Interactive => "interactive",
                ToolExecutionMode::Background => "background",
                ToolExecutionMode::Delegated => "delegated",
            })
        });
        self.trace.push(&format!(
            "execute {}",
            json(&list([
                s(chat_id.as_str()),
                list(tool_calls.iter().map(tool_call_value)),
                mode,
                options.identity_key.as_deref().map_or(Value::Undefined, s),
                options
                    .touched_files
                    .as_ref()
                    .map_or(Value::Undefined, |f| list(f.iter().map(|p| s(p.as_str())))),
            ]))
        ));
        if truthy(&self.spec, "armed") {
            self.trace.push(&format!(
                "options {}",
                json(&list([
                    opt_s(options.task_prompt.as_ref()),
                    Value::Number(
                        options
                            .session_messages
                            .as_ref()
                            .map_or(0, |m| m.borrow().messages.len())
                            as f64
                    ),
                    s(options.agent_state.as_ref().unwrap().phase.as_str()),
                    s(options.strategy.as_ref().unwrap().reviewer.role.as_str()),
                    options
                        .workspace_lease
                        .as_ref()
                        .map_or(Value::Undefined, |l| s(l.id().as_str())),
                ]))
            ));
        }
        let thrown = self.thrown("execute");
        let delegate = self.spec.get("delegate").cloned().unwrap_or(Value::Null);
        let content =
            text(&delegate, "content").unwrap_or_else(|| "delegate says: check the loader".into());
        let is_error = truthy(&delegate, "isError");
        let none = truthy(&delegate, "none");
        let metadata: Option<Object> = delegate
            .get("worker")
            .map(|w| [("workerResult", w.clone())].into_iter().collect());
        Box::pin(async move {
            thrown?;
            if none {
                return Ok(Vec::new());
            }
            Ok(tool_calls
                .iter()
                .map(|c| ToolResult {
                    tool_call_id: c.id.clone(),
                    content: content.clone(),
                    is_error: Some(is_error),
                    metadata: metadata.clone(),
                })
                .collect())
        })
    }

    fn phase_refuses(&self, _tool_name: &str, _phase: AgentPhase) -> bool {
        truthy(&self.spec, "phaseRefuses")
    }

    fn get_log_ring_buffer(&self) -> Vec<LogEntry> {
        Vec::new()
    }

    fn random_uuid(&self) -> String {
        self.uuids.set(self.uuids.get() + 1);
        format!("uuid-{}", self.uuids.get())
    }

    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        self.trace.push(&format!(
            "depsSignal {}",
            json(&list([
                s(prompt.clone()),
                s(title.clone()),
                language_value(language)
            ]))
        ));
        self.thrown("depsSignal")?;
        Ok(signed("d:", signal))
    }
}

impl World {
    fn synthesize(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        self.trace.push(&format!(
            "synthesize {}",
            json(&list([
                s(params.draft.clone()),
                s(params.system_prompt.clone()),
                s(params.agent_state.phase.as_str())
            ]))
        ));
        let thrown = self.thrown("synthesize");
        let out = text(&self.spec, "synth").unwrap_or_else(|| {
            let mut units: Vec<u16> = "final: ".encode_utf16().collect();
            units.extend_from_slice(params.draft.units());
            JsString::from_units(units)
        });
        Box::pin(async move {
            thrown?;
            Ok(out)
        })
    }
}

fn phase_of(name: &str) -> AgentPhase {
    match name {
        "planning" => AgentPhase::Planning,
        "reflecting" => AgentPhase::Reflecting,
        "replanning" => AgentPhase::Replanning,
        _ => AgentPhase::Executing,
    }
}

fn gate_kind(name: &str) -> ControlLoopGateKind {
    match name {
        "reflection_continue" => ControlLoopGateKind::ReflectionContinue,
        "visibility_internal_continue" => ControlLoopGateKind::VisibilityInternalContinue,
        "clarification_internal_continue" => ControlLoopGateKind::ClarificationInternalContinue,
        "verifier_replan" => ControlLoopGateKind::VerifierReplan,
        _ => ControlLoopGateKind::VerifierContinue,
    }
}

fn state_of(spec: &Value, prompt: &JsString) -> AgentState {
    let mut state = create_initial_state(prompt.clone());
    state.phase = phase_of(&lossy(spec, "phase").unwrap_or_default());
    state.iteration = number(spec, "iteration").unwrap_or(0.0);
    let step = |tool: String, success: bool, summary: JsString, timestamp: f64| StepResult {
        tool_name: tool,
        success,
        summary,
        timestamp,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    };
    state.step_results = if spec.get("log").is_some() {
        items(spec, "log")
            .into_iter()
            .map(|v| {
                step(
                    lossy(v, "tool").unwrap(),
                    truthy(v, "ok"),
                    text(v, "summary").unwrap(),
                    sb_rt::date_now() - number(v, "age").unwrap(),
                )
            })
            .collect()
    } else {
        (0..number(spec, "steps").unwrap_or(0.0) as usize)
            .map(|i| {
                step(
                    "file_read".to_owned(),
                    i % 3 != 0,
                    format!("step {i}").as_str().into(),
                    1.0,
                )
            })
            .collect()
    };
    state.consecutive_errors = 1.0;
    state
}

fn action_value(action: &LoopAction) -> Value {
    let status = |st: &Option<ActionStatus>| st.map_or(Value::Undefined, |st| s(st.as_str()));
    let flag = |f: &Option<bool>| f.map_or(Value::Undefined, Value::Bool);
    let state = |st: &AgentState| {
        list([
            s(st.phase.as_str()),
            Value::Number(st.reflection_count),
            opt_s(st.last_reflection.as_ref()),
            Value::Number(st.consecutive_errors),
            list(st.failed_approaches.iter().map(|a| s(a.clone()))),
        ])
    };
    match action {
        LoopAction::Continue { new_state } => {
            obj([("flow", s("continue")), ("state", state(new_state))])
        }
        LoopAction::Done {
            visible_text,
            new_state,
            status: st,
            awaits_answer,
        } => obj([
            ("flow", s("done")),
            ("visibleText", s(visible_text.clone())),
            ("status", status(st)),
            ("awaitsAnswer", flag(awaits_answer)),
            ("state", state(new_state)),
        ]),
        LoopAction::Blocked {
            visible_text,
            status: st,
            awaits_answer,
        } => obj([
            ("flow", s("blocked")),
            ("visibleText", s(visible_text.clone())),
            ("status", status(st)),
            ("awaitsAnswer", flag(awaits_answer)),
        ]),
    }
}

async fn flatten(
    work: impl std::future::Future<Output = Result<LoopAction, InterventionError>> + 'static,
) -> Result<LoopAction, String> {
    let out: Result<LoopAction, InterventionError> = sb_rt::start(work).await;
    out.map_err(|e| e.to_string())
}

fn sync_result(r: Result<LoopAction, InterventionError>) -> Result<LoopAction, String> {
    r.map_err(|e| e.to_string())
}

/// Runs one world on the runtime of the calling thread.
pub fn run_world(spec: &Value, project: &str, kiln: &str) -> Value {
    start_logger();
    let spec = spec.clone();
    let project = project.to_owned();
    let kiln = kiln.to_owned();
    sb_rt::run(async move {
        // The recording's clock is pinned.
        sb_rt::use_virtual_time();
        drive(spec, project, kiln).await
    })
    .unwrap()
}

async fn drive(spec: Value, project: String, kiln: String) -> Value {
    let trace = Trace::new(
        project.clone(),
        kiln.clone(),
        !truthy(&spec, "notDelivered"),
    );
    let world = World::new(spec.clone(), Rc::clone(&trace));
    let prompt = text(&spec, "prompt").unwrap_or_default();
    let task = classification(spec.get("task"));
    let strategy = SupervisorExecutionStrategy {
        task,
        planner: assignment(&world, SupervisorRole::Planner, "planner"),
        executor: assignment(&world, SupervisorRole::Executor, "executor"),
        reviewer: assignment(&world, SupervisorRole::Reviewer, "reviewer"),
        synthesizer: assignment(&world, SupervisorRole::Synthesizer, "synthesizer"),
        uses_multiple_providers: false,
        provider_pinned: false,
    };

    let journal = Rc::new(RefCell::new(ExecutionJournal::new(&prompt)));
    let verification = Rc::new(RefCell::new(SelfVerification::new()));
    let tool_result = |id: &str, content: &str| ToolResult {
        tool_call_id: id.to_owned().into(),
        content: content.into(),
        is_error: Some(false),
        metadata: None,
    };
    for path in items(&spec, "writes") {
        let input: Object = [("path", path.clone()), ("content", s("x"))]
            .into_iter()
            .collect();
        verification
            .borrow_mut()
            .track("file_write", &input, &tool_result("w", "ok"))
            .unwrap();
    }
    if truthy(&spec, "built") {
        verification
            .borrow_mut()
            .track(
                "dotnet_build",
                &Object::default(),
                &tool_result("b", "Build succeeded."),
            )
            .unwrap();
    }
    let deps_status = StradaDepsStatus {
        core_installed: true,
        core_path: Some("/core".into()),
        modules_installed: true,
        modules_path: Some("/modules".into()),
        mcp_installed: true,
        mcp_path: Some("/mcp".to_owned()),
        mcp_version: Value::from("1.0.0"),
        ..StradaDepsStatus::default()
    };
    let conformance = Rc::new(StradaConformanceGuard::new(
        Some(deps_status),
        ConformanceGuardOptions {
            enabled: Some(true),
            project_path: Some(if truthy(&spec, "notDelivered") {
                kiln.clone()
            } else {
                project.clone()
            }),
            ..ConformanceGuardOptions::default()
        },
    ));
    if truthy(&spec, "notDelivered") {
        let config = format!("{kiln}/{}", KILN[0].0);
        let input: Object = [("path", s(config.as_str()))].into_iter().collect();
        conformance
            .track_tool_call("file_write", &input, false, &JsString::default(), None)
            .unwrap();
        let input: Object = [("captureFrames", Value::Number(60.0))]
            .into_iter()
            .collect();
        conformance
            .track_tool_call(
                "unity_playmode_verify",
                &input,
                false,
                &JsString::default(),
                None,
            )
            .unwrap();
    }
    for _ in 0..number(&spec, "asked").unwrap_or(0.0) as usize {
        // An ask is counted once per tool call seen.
        let input: Object = [("path", s("a"))].into_iter().collect();
        conformance
            .track_tool_call("file_read", &input, false, &JsString::default(), None)
            .unwrap();
        conformance.get_prompt().unwrap();
    }
    let session: SessionRef = Rc::new(RefCell::new(Session::default()));
    let tool_names = match spec.get("tools") {
        Some(_) => items(&spec, "tools")
            .into_iter()
            .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
            .collect(),
        None => [
            "file_read",
            "file_write",
            "delegate_analysis",
            "delegate_code_review",
        ]
        .map(str::to_owned)
        .to_vec(),
    };

    let tracker_config = spec.get("trackerConfig").cloned().unwrap_or(Value::Null);
    let tracker = Rc::new(RefCell::new(ControlLoopTracker::new(ControlLoopConfig {
        same_fingerprint_threshold: number(&tracker_config, "sameFingerprintThreshold"),
        hard_cap_replan: number(&tracker_config, "hardCapReplan"),
        hard_cap_block: number(&tracker_config, "hardCapBlock"),
        max_recovery_episodes: number(&tracker_config, "maxRecoveryEpisodes"),
        gate_density_threshold: number(&tracker_config, "gateDensityThreshold"),
        stale_analysis_threshold: number(&tracker_config, "staleAnalysisThreshold"),
        ..ControlLoopConfig::default()
    })));
    for i in 0..number(&spec, "preGates").unwrap_or(0.0) as usize {
        tracker
            .borrow_mut()
            .record_gate(ControlLoopGateEvent {
                kind: gate_kind(&lossy(&spec, "preKind").unwrap_or_default()),
                reason: Some("earlier".into()),
                gate: Some("earlier gate".into()),
                iteration: i as f64,
            })
            .unwrap();
    }

    if let Some(ago) = number(&spec, "intervened") {
        tracker
            .borrow_mut()
            .note_intervention(Some(sb_rt::date_now() - ago));
    }

    let record_trace = Rc::clone(&trace);
    let record_world = Rc::clone(&world);
    let record_phase_outcome = Rc::new(move |p: RecordPhaseOutcomeParams| {
        record_trace.push(&format!(
            "record {}",
            json(&list([
                s(p.chat_id.as_str()),
                s(p.identity_key.as_str()),
                s(p.assignment.role.as_str()),
                s(p.phase.as_str()),
                s(p.status.as_str()),
                p.reason.clone().map_or(Value::Undefined, Value::String),
                p.awaits_owner.map_or(Value::Undefined, Value::Bool),
                telemetry_value(p.telemetry.as_ref()),
            ]))
        ));
        record_world.thrown("record")
    });
    let telemetry_world = Rc::clone(&world);
    let build_telemetry = Rc::new(move |p: BuildPhaseOutcomeTelemetryParams<'_>| {
        telemetry_world.thrown("telemetry")?;
        Ok(Some(PhaseOutcomeTelemetry {
            verifier_decision: p.verifier_decision,
            retry_count: p.state.map(|s| s.reflection_count),
            failure_fingerprint: p.failure_reason.map(JsString::to_string_lossy),
            input_tokens: p.usage.map(|u| u.input_tokens),
            ..PhaseOutcomeTelemetry::default()
        }))
    });
    let core = HandlerCore {
        chat_id: "chat-1".to_owned(),
        identity_key: "user-1".to_owned(),
        prompt: prompt.clone(),
        response_text: text(&spec, "response"),
        response_usage: Some(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            total_tokens: 2.0,
            ..TokenUsage::default()
        }),
        execution_strategy: Rc::new(strategy),
        execution_journal: Rc::clone(&journal),
        self_verification: Rc::clone(&verification),
        strada_conformance: conformance,
        task_started_at_ms: sb_rt::date_now()
            - 1_000_000.0
            - number(&spec, "seq").unwrap_or(0.0) * 100_000.0,
        current_tool_names: tool_names,
        current_assignment: assignment(&world, SupervisorRole::Executor, "executor"),
        intervention_deps: Rc::clone(&world) as Rc<dyn InterventionDeps>,
        session: Rc::clone(&session),
        record_phase_outcome,
        build_phase_outcome_telemetry: build_telemetry,
        usage_handler: None,
        parent_run: None,
    };

    let collector =
        truthy(&spec, "collector").then(|| Rc::new(RefCell::new(WorkerRunCollector::default())));
    let language = match lossy(&spec, "language").as_deref() {
        Some("tr") => ProgressLanguage::Tr,
        Some("de") => ProgressLanguage::De,
        _ => ProgressLanguage::En,
    };
    let emit_trace = Rc::clone(&trace);
    let hand = || Rc::clone(&world);
    let (emit_world, signal_world, context_world) = (hand(), hand(), hand());
    let (format_world, append_world, transcript_world) = (hand(), hand(), hand());
    let signal_trace = Rc::clone(&trace);
    let format = lossy(&spec, "format");
    let append_trace = Rc::clone(&trace);
    let synth_world = Rc::clone(&world);
    let persist_trace = Rc::clone(&trace);
    let persist_world = Rc::clone(&world);
    let bg = BgHandlerContext {
        progress_assessment_enabled: spec.get("assessment").and_then(Value::as_bool),
        control_loop_tracker: Rc::clone(&tracker),
        worker_collector: collector.clone(),
        progress_title: text(&spec, "title").unwrap_or_else(|| "Title".into()),
        progress_language: language,
        iteration: number(&spec, "iteration").unwrap_or(3.0),
        workspace_lease: truthy(&spec, "lease").then(|| Rc::new(Lease) as Rc<dyn WorkspaceLease>),
        system_prompt: "SYSTEM".into(),
        emit_progress: Rc::new(move |m: TaskProgressUpdate| {
            let line = match &m {
                TaskProgressUpdate::Signal(m) => list([
                    s(m.kind.as_str()),
                    s(m.message.clone()),
                    opt_s(m.user_summary.as_ref()),
                    m.files
                        .as_ref()
                        .map_or(Value::Undefined, |f| list(f.iter().map(|p| s(p.as_str())))),
                    m.delegation_type.as_deref().map_or(Value::Undefined, s),
                ]),
                TaskProgressUpdate::Text(t) => s(t.clone()),
            };
            emit_trace.push(&format!("progress {}", json(&line)));
            emit_world.thrown("progress")
        }),
        build_structured_progress_signal: Rc::new(
            move |prompt: &JsString,
                  title: &JsString,
                  signal: TaskProgressSignal,
                  language: Option<ProgressLanguage>| {
                signal_trace.push(&format!(
                    "signal {}",
                    json(&list([
                        s(prompt.clone()),
                        s(title.clone()),
                        language_value(language)
                    ]))
                ));
                signal_world.thrown("signal")?;
                Ok(signed("s:", signal))
            },
        ),
        get_clarification_context: Rc::new(move || {
            context_world.thrown("context")?;
            Ok(clarification_context())
        }),
        format_boundary_visible_text: Rc::new(move |d: &InteractionBoundaryDecision| {
            format_world.thrown("format")?;
            Ok(match format.as_deref() {
                Some("empty") => Some(JsString::default()),
                Some("absent") => None,
                _ => {
                    let mut out: Vec<u16> =
                        format!("[{}] ", d.kind.as_str()).encode_utf16().collect();
                    out.extend_from_slice(d.visible_text.clone().unwrap_or_default().units());
                    Some(JsString::from_units(out))
                }
            })
        }),
        append_visible_assistant_message: Rc::new(
            move |session: &SessionRef, content: &JsString| {
                append_trace.push(&format!("append {}", json(&s(content.clone()))));
                append_world.thrown("append")?;
                session.borrow_mut().messages.push(Rc::new(object([
                    ("role", "assistant".into()),
                    ("content", Value::String(content.clone())),
                ])));
                Ok(())
            },
        ),
        synthesize_user_facing_response: Rc::new(move |params| synth_world.synthesize(params)),
        persist_session_to_memory: Rc::new(
            move |chat_id: String, messages: Vec<Message>, force| {
                persist_trace.push(&format!(
                    "persist {}",
                    json(&list([
                        s(chat_id.as_str()),
                        Value::Number(messages.len() as f64),
                        Value::Bool(force)
                    ]))
                ));
                let thrown = persist_world.thrown("persist");
                Box::pin(async move { thrown })
            },
        ),
        get_visible_transcript: Rc::new(move |session: &SessionRef| {
            transcript_world.thrown("transcript")?;
            Ok(session.borrow().messages.clone())
        }),
    };
    let interactive = InteractiveHandlerContext {
        system_prompt: "SYSTEM".into(),
        progress_assessment_enabled: spec.get("assessment").and_then(Value::as_bool),
        control_loop_tracker: (!truthy(&spec, "noTracker")).then(|| Rc::clone(&tracker)),
    };

    let mut state = state_of(&spec, &prompt);
    let entry = lossy(&spec, "entry").unwrap_or_default();
    let task_classification = spec.get("classification").map(|v| classification(Some(v)));
    let daemon_mode = spec.get("daemon").and_then(Value::as_bool);

    sb_rt::yield_now().await;
    let running = Rc::new(Cell::new(true));
    let spinning = Rc::clone(&running);
    let ticked = Rc::clone(&trace);
    let spinner = sb_rt::start(async move {
        loop {
            sb_rt::yield_now().await;
            if !spinning.get() || ticked.ticks.get() >= 400 {
                break;
            }
            ticked.ticks.set(ticked.ticks.get() + 1);
        }
    });

    // Each round goes on from the state the one before left.
    for _ in 0..number(&spec, "rounds").unwrap_or(1.0) as usize {
        let result: Result<LoopAction, String> = match entry.as_str() {
            "bgEnd" => {
                flatten(handle_bg_end_turn(
                    state.clone(),
                    BgEndTurnContext {
                        core: core.clone(),
                        bg: bg.clone(),
                        task_classification,
                        daemon_mode,
                    },
                ))
                .await
            }
            "ixEnd" => {
                flatten(handle_interactive_end_turn(
                    state.clone(),
                    InteractiveEndTurnContext {
                        core: core.clone(),
                        interactive: interactive.clone(),
                        default_language: lossy(&spec, "defaultLanguage")
                            .unwrap_or_else(|| "en".to_owned()),
                        profile_language: lossy(&spec, "profileLanguage"),
                    },
                ))
                .await
            }
            "bgDone" => {
                flatten(handle_bg_reflection_done(
                    state.clone(),
                    BgReflectionContext {
                        core: core.clone(),
                        bg: bg.clone(),
                    },
                ))
                .await
            }
            "bgReplan" => {
                let out = sync_result(handle_bg_reflection_replan(
                    &state,
                    &BgReflectionContext {
                        core: core.clone(),
                        bg: bg.clone(),
                    },
                ));
                // A synchronous handler's throw leaves nothing to await.
                if out.is_ok() {
                    sb_rt::yield_now().await;
                }
                out
            }
            "bgContinue" => {
                flatten(handle_bg_reflection_continue(
                    state.clone(),
                    BgReflectionContext {
                        core: core.clone(),
                        bg: bg.clone(),
                    },
                ))
                .await
            }
            "ixDone" => {
                flatten(handle_interactive_reflection_done(
                    state.clone(),
                    InteractiveReflectionContext {
                        core: core.clone(),
                        interactive: interactive.clone(),
                    },
                ))
                .await
            }
            "ixReplan" => {
                let out = sync_result(handle_interactive_reflection_replan(
                    &state,
                    &InteractiveReflectionContext {
                        core: core.clone(),
                        interactive: interactive.clone(),
                    },
                ));
                // A synchronous handler's throw leaves nothing to await.
                if out.is_ok() {
                    sb_rt::yield_now().await;
                }
                out
            }
            "ixContinue" => {
                let response = ProviderResponse {
                    text: text(&spec, "response").unwrap_or_default(),
                    tool_calls: Vec::new(),
                    stop_reason: match lossy(&spec, "stopReason").as_deref() {
                        Some("max_tokens") => StopReason::MaxTokens,
                        Some("tool_use") => StopReason::ToolUse,
                        _ => StopReason::EndTurn,
                    },
                    usage: None,
                    served_by: None,
                    meta: None,
                    auxiliary_usage: None,
                };
                flatten(handle_interactive_reflection_continue(
                    state.clone(),
                    InteractiveReflectionContext {
                        core: core.clone(),
                        interactive: interactive.clone(),
                    },
                    response,
                ))
                .await
            }
            other => panic!("unknown entry {other}"),
        };
        let line = match &result {
            Ok(action) => format!("result {}", json(&action_value(action))),
            Err(message) => format!("result threw {message}"),
        };
        trace.push(&line);
        let Ok(LoopAction::Continue { new_state }) = result else {
            break;
        };
        state = AgentState {
            phase: state.phase,
            ..new_state
        };
    }
    running.set(false);
    spinner.await;
    for entry in trace.logs() {
        trace.raw(&format!("log {entry}"));
    }
    let messages = list(
        session
            .borrow()
            .messages
            .iter()
            .map(|m| Value::Object((**m).clone())),
    );
    trace.raw(&format!("session {}", json(&messages)));
    trace.raw(&format!(
        "journal {}",
        json(&s(journal
            .borrow()
            .build_prompt_section(&AgentPhase::Executing)))
    ));
    if let Some(collector) = &collector {
        let summary = collector
            .borrow()
            .verifier_summary
            .as_ref()
            .map_or(Value::Undefined, |text| s(text.clone()));
        // `collector ${JSON.stringify(undefined)}`.
        let line = match summary {
            Value::Undefined => "undefined".to_owned(),
            v => json(&v),
        };
        trace.raw(&format!("collector {line}"));
    }
    if truthy(&spec, "armed") {
        let words = |all: &[String]| list(all.iter().map(|w| s(w.as_str())));
        let insights = journal.borrow().get_learned_insights();
        let at = tracker.borrow().last_intervention_at();
        let since = if at == 0.0 {
            0.0
        } else {
            sb_rt::date_now() - at
        };
        trace.raw(&format!(
            "interventions {}",
            json(&list([
                Value::Number(since),
                Value::Number(f64::from(
                    tracker.borrow().get_consecutive_text_only_gates()
                )),
                list(insights.into_iter().map(Value::String)),
            ]))
        ));
        let verified = verification.borrow().get_state();
        trace.raw(&format!(
            "verified {}",
            json(&list([
                words(&verified.touched_files),
                words(&verified.pending_files),
                Value::Bool(verified.has_compilable_changes),
            ]))
        ));
        if let Some(collector) = &collector {
            let collector = collector.borrow();
            let tools = collector.tool_trace.iter().map(|t| {
                obj([
                    ("toolName", s(t.tool_name.as_str())),
                    ("success", Value::Bool(t.success)),
                    ("summary", s(t.summary.clone())),
                    ("timestamp", Value::Number(sb_rt::date_now() - t.timestamp)),
                    (
                        "workspaceId",
                        t.workspace_id.as_deref().map_or(Value::Undefined, s),
                    ),
                ])
            });
            let children = collector
                .child_worker_results
                .iter()
                .map(|w| list([s(w.final_summary.clone()), words(&w.touched_files)]));
            trace.raw(&format!(
                "delegated {}",
                json(&list([list(tools), list(children)]))
            ));
        }
    }
    trace.take()
}
