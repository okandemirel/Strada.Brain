//! Replays `W7-ENG2/dispatch.ts`: the port's reflection, end-turn, plan and parse dispatch over
//! the real handlers and a real session manager. The handlers' collaborators are those of
//! W7-TURN2's replay. `SB_HELD_OUT_ENG2` names a folder with further recordings.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common_eng2;
#[path = "../../sb-turn/tests/common_w7t2/mod.rs"]
mod common_w7t2;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use common_eng2::deps::{MockDeps, NoProviders};
use common_eng2::{array, flag, items, js_text, number, object, run_context, text};
use common_w7t2::{Trace, World, provider_of, start_logger};
use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::tasks::types::{TaskProgressSignal, TaskProgressUpdate};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions};
use sb_engine::agent_core::engine::accounting::PhaseRecorder;
use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use sb_engine::agent_core::engine::reflection::{
    AutonomyCheck, ProactiveDecomposition, ReactiveDecomposition, TaskContextView,
    port_dispatch_end_turn, port_dispatch_reflection, port_handle_plan_phase,
    port_parse_reflection_decision,
};
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_records::tasks::chat_work_store::ChatWorkStore;
use sb_replay::{Outcome, assert_replay};
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, SessionManager, SessionManagerDeps,
};
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_intervention_pipeline::WorkerRunCollector;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::InterventionDeps;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_turn::agents::orchestrator_write_gate::{ChatWork, waiting_person_of};
use sb_verify::agents::autonomy::control_loop_tracker::{ControlLoopConfig, ControlLoopTracker};
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::{
    record_unverified_notice, reset_unverifiable_state, unverifiable_run_key,
};

fn s(v: &str) -> Value {
    Value::String(v.into())
}

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

/// What the engine's own mocks throw; the handlers' mocks count theirs.
struct Fails {
    who: Option<String>,
    at: f64,
    count: Cell<f64>,
}

impl Fails {
    fn check(&self, who: &str) -> Result<(), AppError> {
        if self.who.as_deref() != Some(who) {
            return Ok(());
        }
        self.count.set(self.count.get() + 1.0);
        if self.count.get() > self.at {
            return Err(AppError::new(format!("{who} broke")));
        }
        Ok(())
    }
}

struct Channel(Rc<Trace>, Rc<Fails>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, _chat: &str, _body: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat: &str,
        body: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.push(&format!(
            "send {}",
            json(&array(vec![s(chat), Value::String(body.clone())]))
        ));
        self.1.check("send")
    }
}

struct Gate(Option<JsString>);
impl InteractionPolicy for Gate {
    fn get(&self, _chat: &str) -> Option<InteractionGateState> {
        self.0.as_ref().map(|plan| InteractionGateState {
            kind: "plan-review-required",
            reason: JsString::new(),
            requested_at: 0.0,
            blocks_write: true,
            plan_text: Some(plan.clone()),
            requested_by: String::new(),
        })
    }
}

struct Router(Rc<Trace>, Rc<Fails>);
impl PhaseRecorder for Router {
    fn record_execution_trace(&self, _record: ExecutionTrace) -> Result<(), AppError> {
        Ok(())
    }
    fn record_phase_outcome(&self, r: PhaseOutcome) -> Result<(), AppError> {
        self.0.push(&format!(
            "router {}",
            json(&array(vec![
                s(&r.provider),
                r.model.map_or(Value::Null, |m| s(&m)),
                s(r.role.as_str()),
                s(r.phase.as_str()),
                s(r.source.as_str()),
                s(r.status.as_str()),
                Value::String(r.reason),
            ]))
        ));
        self.1.check("router")
    }
}

struct Tasks(Rc<Trace>, Rc<Fails>, Value);
impl TaskControl for Tasks {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<sb_contracts::tasks::types::Task, AppError> {
        let o = options.unwrap();
        let spec = &self.2;
        let user_content = o.user_content.as_ref().map(|c| match c {
            sb_contracts::traits::TaskControlSubmitOptionsUserContent::V0(t) => s(t),
            sb_contracts::traits::TaskControlSubmitOptionsUserContent::Array(_) => {
                spec.get("userContent").cloned().unwrap_or(Value::Null)
            }
        });
        self.0.push(&format!(
            "submit {}",
            json(&array(vec![
                s(&chat_id),
                s(&channel_type),
                s(&prompt),
                o.goal_tree
                    .as_ref()
                    .map_or(Value::Null, |t| Value::Number(t.nodes.len() as f64)),
                o.force_shared_planning.map_or(Value::Null, Value::Bool),
                user_content.unwrap_or(Value::Null),
                o.attachments
                    .as_ref()
                    .map_or(Value::Null, |a| Value::Number(a.len() as f64)),
                o.conversation_id.as_deref().map_or(Value::Undefined, s),
                o.user_id.as_deref().map_or(Value::Undefined, s),
            ]))
        ));
        self.1.check("submit")?;
        let seq = number(spec, "seq").unwrap() as u64;
        Ok(sb_contracts::tasks::types::Task {
            estimated_cost_usd: None,
            id: format!("task-{seq}"),
            chat_id,
            channel_type,
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: text(spec, "campaign"),
            title: JsString::new(),
            status: sb_contracts::tasks::types::TaskStatus::Pending,
            prompt: JsString::new(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 0.0,
            updated_at: 0.0,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: match text(spec, "origin").as_deref() {
                Some("user") => Some(sb_contracts::daemon::daemon_types::TaskOrigin::User),
                Some("daemon") => Some(sb_contracts::daemon::daemon_types::TaskOrigin::Daemon),
                _ => None,
            },
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        })
    }
    fn get_status(
        &self,
        _task_id: String,
    ) -> Result<Option<sb_contracts::tasks::types::Task>, AppError> {
        Ok(None)
    }
    fn list_active_tasks(
        &self,
        _chat_id: String,
    ) -> Result<Vec<sb_contracts::tasks::types::Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_all_active_tasks(&self) -> Result<Vec<sb_contracts::tasks::types::Task>, AppError> {
        Ok(Vec::new())
    }
    fn fail(&self, _task_id: String, _error: String) -> Result<(), AppError> {
        Ok(())
    }
}

struct Lease(String);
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
        self.0.clone()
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

fn clarification() -> ClarificationContext {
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

fn mode(text: &str) -> ToolExecutionMode {
    match text {
        "interactive" => ToolExecutionMode::Interactive,
        "delegated" => ToolExecutionMode::Delegated,
        _ => ToolExecutionMode::Background,
    }
}

fn phase(text: &str) -> AgentPhase {
    match text {
        "planning" => AgentPhase::Planning,
        "replanning" => AgentPhase::Replanning,
        "reflecting" => AgentPhase::Reflecting,
        _ => AgentPhase::Executing,
    }
}

fn state_of(spec: &Value, prompt: &JsString) -> AgentState {
    let mut state = create_initial_state(prompt.clone());
    state.phase = phase(&text(spec, "phase").unwrap_or_default());
    state.iteration = number(spec, "iteration").unwrap_or(0.0);
    state.step_results = (0..number(spec, "steps").unwrap_or(0.0) as usize)
        .map(|i| StepResult {
            tool_name: "file_read".to_owned(),
            success: i % 3 != 0,
            summary: format!("step {i}").as_str().into(),
            timestamp: 1.0,
            error_category: None,
            input_signature: None,
            target_path: None,
            command: None,
        })
        .collect();
    state.consecutive_errors = 1.0;
    state
}

fn state_value(state: &AgentState) -> Value {
    array(vec![
        s(state.phase.as_str()),
        state.plan.clone().map_or(Value::Null, Value::String),
        Value::Number(state.reflection_count),
        state
            .last_reflection
            .clone()
            .map_or(Value::Null, Value::String),
        Value::Number(state.consecutive_errors),
        array(
            state
                .failed_approaches
                .iter()
                .map(|a| Value::String(a.clone()))
                .collect(),
        ),
        Value::Bool(state.loop_detection_blocked),
    ])
}

fn yield_value(y: &PlanPhaseYield) -> Value {
    let text = |t: &JsString| Value::String(t.clone());
    match y {
        PlanPhaseYield::ShowPlan { visible_text } => object(vec![
            ("kind", Some(s("show_plan"))),
            ("visibleText", Some(text(visible_text))),
        ]),
        PlanPhaseYield::AskUser {
            question,
            visible_text,
        } => object(vec![
            ("kind", Some(s("ask_user"))),
            ("question", Some(text(question))),
            ("visibleText", Some(text(visible_text))),
        ]),
        PlanPhaseYield::PlanReview { visible_text } => object(vec![
            ("kind", Some(s("plan_review"))),
            ("visibleText", Some(text(visible_text))),
        ]),
        PlanPhaseYield::GoalHandoff { visible_text } => object(vec![
            ("kind", Some(s("goal_handoff"))),
            ("visibleText", Some(text(visible_text))),
        ]),
    }
}

async fn drive(spec: Value, project: String) -> Value {
    let trace = Trace::new(project.clone(), "<kiln>".to_owned(), true);
    let world = World::new(spec.clone(), Rc::clone(&trace));
    let fails = Rc::new(Fails {
        who: text(&spec, "fail"),
        at: number(&spec, "failAt").unwrap_or(0.0),
        count: Cell::new(0.0),
    });
    let prompt = js_text(&spec, "prompt").unwrap_or_default();
    let assignment = |role: SupervisorRole, name: &str| SupervisorAssignment {
        role,
        provider_name: format!("p-{name}"),
        model_id: Some(format!("m-{name}")),
        served_by: None,
        provider: provider_of(&world),
        substitution: None,
        reason: "because".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
    };
    let strategy = SupervisorExecutionStrategy {
        task: TaskClassification {
            r#type: TaskType::CodeGeneration,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        },
        planner: assignment(SupervisorRole::Planner, "planner"),
        executor: assignment(SupervisorRole::Executor, "executor"),
        reviewer: assignment(SupervisorRole::Reviewer, "reviewer"),
        synthesizer: assignment(SupervisorRole::Synthesizer, "synthesizer"),
        uses_multiple_providers: false,
        provider_pinned: false,
    };
    let journal = Rc::new(RefCell::new(
        sb_verify::agents::autonomy::execution_journal::ExecutionJournal::new(&prompt),
    ));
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
    if flag(&spec, "built") {
        verification
            .borrow_mut()
            .track(
                "dotnet_build",
                &Object::default(),
                &tool_result("b", "Build succeeded."),
            )
            .unwrap();
    }
    let conformance = Rc::new(StradaConformanceGuard::new(
        Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some("/core".into()),
            modules_installed: true,
            modules_path: Some("/modules".into()),
            mcp_installed: true,
            mcp_path: Some("/mcp".to_owned()),
            mcp_version: Value::from("1.0.0"),
            ..StradaDepsStatus::default()
        }),
        ConformanceGuardOptions {
            enabled: Some(true),
            project_path: Some(project.clone()),
            ..ConformanceGuardOptions::default()
        },
    ));
    let tracker = Rc::new(RefCell::new(ControlLoopTracker::new(
        ControlLoopConfig::default(),
    )));

    let gate = js_text(&spec, "gatePlan");
    let manager = SessionManager::new(SessionManagerDeps {
        channel: Rc::new(Channel(Rc::clone(&trace), Rc::clone(&fails))),
        interaction_policy: Rc::new(Gate(gate)),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: None,
        session_summarizer: None,
        re_retrieval_config: None,
        embedding_provider: None,
        rag_pipeline: None,
        instinct_retriever: None,
        event_emitter: None,
        task_execution_store: None,
        sessions_dir: None,
    })
    .unwrap();
    let session = manager.get_or_create_session("chat-1").unwrap();
    let user_content = spec
        .get("userContent")
        .cloned()
        .unwrap_or_else(|| Value::String(prompt.clone()));
    manager.append_visible_user_message(&session, user_content);
    if flag(&spec, "rejected") {
        let messages = &mut session.borrow_mut().messages;
        let parse = |t: &str| {
            let v: Value = sb_js::json::parse(t).unwrap();
            Rc::new(v.as_object().unwrap().clone())
        };
        messages.push(parse(
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"t1","name":"shell_exec","input":{"command":"rm -rf x"}}]}"#,
        ));
        messages.push(parse(
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"Self-managed write review rejected: it deletes a tree","is_error":true}]}"#,
        ));
        if flag(&spec, "replaced") {
            messages.push(parse(
                r#"{"role":"assistant","content":"","tool_calls":[{"id":"t2","name":"file_write","input":{}}]}"#,
            ));
            messages.push(parse(
                r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"t2","content":"ok"}]}"#,
            ));
        }
    }
    let seq = number(&spec, "seq").unwrap();
    let started_at = sb_rt::date_now() - 1_000_000.0 - seq * 100_000.0;
    reset_unverifiable_state();
    if flag(&spec, "notice") {
        record_unverified_notice(
            &unverifiable_run_key("chat-1", started_at),
            Some(&"Not verified: the thing cannot be checked here.".into()),
        );
    }

    let db = sb_sqlite::Db::spawn().unwrap();
    let connection = db.open(":memory:").unwrap();
    let store = Rc::new(ChatWorkStore::new(db.clone(), connection.clone()).unwrap());
    let chat_work: ChatWork = {
        let store = Rc::clone(&store);
        Rc::new(move || Ok(Rc::clone(&store)))
    };

    let engine = |name: &'static str| (Rc::clone(&trace), Rc::clone(&fails), name);
    let language = |key: &str| {
        if text(&spec, key).as_deref() == Some("tr") {
            ProgressLanguage::Tr
        } else {
            ProgressLanguage::En
        }
    };
    let collector =
        flag(&spec, "collector").then(|| Rc::new(RefCell::new(WorkerRunCollector::default())));
    let (classify_trace, _, _) = engine("classify");
    let (gate_trace, gate_fails, _) = engine("gate");
    let (signal_trace, signal_fails, _) = engine("signal");
    let (context_trace, context_fails, _) = engine("context");
    let (deps_trace, _, _) = engine("deps");
    let (pro_trace, pro_fails, _) = engine("proactive");
    let (re_trace, re_fails, _) = engine("reactive");
    let synth_world = Rc::clone(&world);
    let intervention_world = Rc::clone(&world);
    let dm_trace = Rc::clone(&trace);
    struct Dm(Rc<Trace>, bool);
    impl AutonomyCheck for Dm {
        fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool {
            self.0.push(&format!(
                "dm {}",
                json(&array(vec![s(chat_id), user_id.map_or(Value::Null, s)]))
            ));
            self.1
        }
        fn init_from_profile(
            &self,
            _chat_id: &str,
            _preferences: sb_security::security::dm_policy::AutonomousPreferences,
            _user_id: Option<&str>,
        ) {
        }
    }
    let task = TaskClassification {
        r#type: TaskType::CodeGeneration,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    };
    let deps = Rc::new(MockDeps {
        session_manager: Rc::clone(&manager),
        router: Some(Rc::new(Router(Rc::clone(&trace), Rc::clone(&fails)))),
        provider_manager: Rc::new(NoProviders),
        classify: Rc::new(move |p: &str| {
            classify_trace.push(&format!("classify {}", json(&s(p))));
            task
        }),
        system_prompt: "SYSTEM".into(),
        progress_assessment: flag(&spec, "assessment"),
        task_manager: (!flag(&spec, "noTaskManager")).then(|| {
            Rc::new(Tasks(Rc::clone(&trace), Rc::clone(&fails), spec.clone()))
                as Rc<dyn TaskControl>
        }),
        dm: spec
            .get("dm")
            .and_then(Value::as_bool)
            .map(|on| Rc::new(Dm(dm_trace, on)) as Rc<dyn AutonomyCheck>),
        task_context: (!flag(&spec, "noRunId")).then(|| TaskContextView {
            identity_key: None,
            task_run_id: Some(format!("run-{seq}")),
        }),
        require_plan_review: Rc::new(move |chat, reason, plan, by| {
            gate_trace.push(&format!(
                "requirePlanReview {}",
                json(&array(vec![
                    s(chat),
                    s(reason),
                    Value::String(plan.clone()),
                    s(by)
                ]))
            ));
            gate_fails.check("gate")
        }),
        intervention: Rc::new(move |prompt| {
            deps_trace.push(&format!(
                "buildInterventionDeps {}",
                json(&Value::String(prompt()))
            ));
            Ok(Rc::clone(&intervention_world) as Rc<dyn InterventionDeps>)
        }),
        signal: Rc::new(
            move |prompt: &JsString,
                  title: &JsString,
                  mut signal: TaskProgressSignal,
                  language: Option<ProgressLanguage>| {
                signal_trace.push(&format!(
                    "signal {}",
                    json(&array(vec![
                        Value::String(prompt.clone()),
                        Value::String(title.clone()),
                        language.map_or(Value::Null, |l| s(match l {
                            ProgressLanguage::Tr => "tr",
                            ProgressLanguage::En => "en",
                            _ => "other",
                        })),
                    ]))
                ));
                signal_fails.check("signal")?;
                let mut summary: Vec<u16> = "s:".encode_utf16().collect();
                summary.extend_from_slice(signal.message.units());
                signal.user_summary = Some(JsString::from_units(summary));
                Ok(signal)
            },
        ),
        clarification: Rc::new(move || {
            context_trace.push("clarificationContext");
            context_fails.check("context")?;
            Ok(clarification())
        }),
        synthesize: Rc::new(move |params| {
            InterventionDeps::synthesize_user_facing_response(synth_world.as_ref(), params)
        }),
        proactive: Rc::new(move |o: ProactiveDecomposition| {
            pro_trace.push(&format!(
                "proactive {}",
                json(&array(vec![
                    s(&o.conversation_scope),
                    Value::String(o.user_message.clone()),
                    s(&o.chat_id),
                    s(o.agent_state.phase.as_str()),
                ]))
            ));
            let thrown = pro_fails.check("proactive");
            Box::pin(async move {
                thrown?;
                let mut state = o.agent_state;
                state.phase = AgentPhase::Executing;
                state.plan = Some("decomposed".into());
                Ok(state)
            })
        }),
        reactive: Rc::new(move |o: ReactiveDecomposition| {
            re_trace.push(&format!(
                "reactive {}",
                json(&array(vec![
                    s(&o.conversation_scope),
                    s(&o.chat_id),
                    Value::String(o.response_text.clone()),
                ]))
            ));
            let thrown = re_fails.check("reactive");
            Box::pin(async move { thrown })
        }),
        chat_work: Rc::clone(&chat_work),
    });

    let (progress_trace, progress_fails, _) = engine("progress");
    let tool_exec = text(&spec, "toolExecMode").or_else(|| text(&spec, "mode"));
    let attachments = spec.get("attachments").map(|_| {
        vec![Attachment {
            r#type: sb_contracts::channels::channel_messages_interface::AttachmentType::File,
            name: "a.txt".to_owned(),
            url: None,
            data: None,
            mime_type: None,
            size: None,
        }]
    });
    let mut ctx: EngineRunContext = run_context();
    ctx.session = session.clone();
    ctx.chat_id = "chat-1".to_owned();
    ctx.identity_key = "user-1".to_owned();
    ctx.request_text = prompt.clone();
    ctx.execution_strategy = RefCell::new(Some(strategy));
    ctx.last_assignment = RefCell::new(Some(assignment(SupervisorRole::Executor, "executor")));
    ctx.last_tool_names = RefCell::new(
        [
            "file_read",
            "file_write",
            "delegate_analysis",
            "delegate_code_review",
        ]
        .map(str::to_owned)
        .to_vec(),
    );
    ctx.execution_journal = Rc::clone(&journal);
    ctx.self_verification = Rc::clone(&verification);
    ctx.strada_conformance = conformance;
    ctx.control_loop_tracker = Some(tracker);
    ctx.task_started_at_ms = started_at;
    ctx.system_prompt = RefCell::new("SYSTEM".into());
    ctx.progress_title = "Title".into();
    ctx.progress_language = language("language");
    ctx.emit_progress = Rc::new(move |m: TaskProgressUpdate| {
        let line = match &m {
            TaskProgressUpdate::Signal(m) => array(vec![
                s(m.kind.as_str()),
                Value::String(m.message.clone()),
                m.user_summary.clone().map_or(Value::Null, Value::String),
            ]),
            TaskProgressUpdate::Text(t) => Value::String(t.clone()),
        };
        progress_trace.push(&format!("progress {}", json(&line)));
        progress_fails.check("progress")
    });
    ctx.worker_collector = collector.clone();
    ctx.memory_owner_id = text(&spec, "owner");
    ctx.tool_exec_mode = mode(&tool_exec.unwrap_or_default());
    ctx.conversation_scope = text(&spec, "scope");
    ctx.attachments = attachments;
    ctx.channel_type = text(&spec, "channelType");
    ctx.user_id = text(&spec, "userId");
    ctx.profile_language = text(&spec, "profileLanguage");
    ctx.workspace_lease = flag(&spec, "lease")
        .then(|| Rc::new(Lease(format!("{project}/lease"))) as Rc<dyn WorkspaceLease>);
    let ctx = Rc::new(ctx);

    let state = state_of(&spec, &prompt);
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

    let response = js_text(&spec, "response").unwrap_or_default();
    let run_mode = if text(&spec, "mode").as_deref() == Some("interactive") {
        RunnerMode::Interactive
    } else {
        RunnerMode::Background
    };
    let deps: Rc<dyn sb_engine::agent_core::engine::reflection::ReflectionDeps> = deps;
    let result: Result<Value, AppError> = match text(&spec, "op").unwrap().as_str() {
        "reflection" => {
            let decision = match text(&spec, "decision").unwrap().as_str() {
                "DONE" => ReflectionDecision::Done,
                "DONE_WITH_SUGGESTIONS" => ReflectionDecision::DoneWithSuggestions,
                "REPLAN" => ReflectionDecision::Replan,
                _ => ReflectionDecision::Continue,
            };
            let params = DispatchReflectionParams {
                mode: run_mode,
                agent_state: state,
                decision,
                response_text: response,
                chat_id: "chat-1".to_owned(),
                session: session.clone(),
                run_scope: None,
            };
            sb_rt::start(port_dispatch_reflection(
                Rc::clone(&deps),
                params,
                Rc::clone(&ctx),
            ))
            .await
            .map(|out| {
                object(vec![
                    ("agentState", Some(state_value(&out.agent_state))),
                    ("terminal", Some(Value::Bool(out.terminal))),
                    ("reason", out.reason.map(|r| s(&r))),
                    (
                        "awaitsAnswer",
                        out.awaits_answer.then_some(Value::Bool(true)),
                    ),
                    (
                        "extendRequested",
                        out.extend_requested.then_some(Value::Bool(true)),
                    ),
                ])
            })
        }
        "endTurn" => {
            let params = DispatchEndTurnParams {
                mode: run_mode,
                agent_state: state,
                response_text: response,
                chat_id: "chat-1".to_owned(),
                session: session.clone(),
                run_scope: None,
            };
            sb_rt::start(port_dispatch_end_turn(
                Rc::clone(&deps),
                params,
                Rc::clone(&ctx),
            ))
            .await
            .map(|out| {
                object(vec![
                    ("agentState", Some(state_value(&out.agent_state))),
                    ("finalText", Some(Value::String(out.final_text))),
                    ("continueRun", out.continue_run.then_some(Value::Bool(true))),
                    (
                        "terminalStatus",
                        out.terminal_status.map(|t| {
                            s(match t {
                                UnfinishedStatus::Failed => "failed",
                                UnfinishedStatus::Blocked => "blocked",
                            })
                        }),
                    ),
                    (
                        "awaitsAnswer",
                        out.awaits_answer.then_some(Value::Bool(true)),
                    ),
                ])
            })
        }
        "plan" => {
            let params = PlanPhaseParams {
                mode: run_mode,
                agent_state: state,
                response_text: response,
                provider_name: "p".to_owned(),
                model_id: text(&spec, "model"),
                chat_id: "chat-1".to_owned(),
                tool_call_count: number(&spec, "toolCallCount").unwrap_or(0.0),
            };
            sb_rt::start(port_handle_plan_phase(
                Rc::clone(&deps),
                params,
                Rc::clone(&ctx),
            ))
            .await
            .map(|out| {
                object(vec![
                    ("agentState", Some(state_value(&out.agent_state))),
                    ("yield", out.r#yield.as_ref().map(yield_value)),
                ])
            })
        }
        _ => {
            let params = ParseReflectionDecisionParams {
                agent_state: state,
                response_text: response,
                provider_name: "p".to_owned(),
                model_id: text(&spec, "model"),
            };
            sb_rt::start(port_parse_reflection_decision(params, Rc::clone(&ctx)))
                .await
                .map(|out| {
                    object(vec![
                        ("decision", Some(s(out.decision.as_str()))),
                        ("wasOverride", Some(Value::Bool(out.was_override))),
                    ])
                })
        }
    };
    let line = match &result {
        Ok(v) => format!("result {}", json(v)),
        Err(e) => format!("result threw {}", e.message),
    };
    trace.push(&line);
    running.set(false);
    spinner.await;
    for entry in trace.logs() {
        trace.raw(&format!("log {entry}"));
    }
    let messages = |list: &[sb_session::agents::message::Message]| {
        array(list.iter().map(|m| Value::Object((**m).clone())).collect())
    };
    trace.raw(&format!(
        "session {}",
        json(&messages(&session.borrow().messages))
    ));
    trace.raw(&format!(
        "visible {}",
        json(&messages(&manager.get_visible_transcript(&session)))
    ));
    trace.raw(&format!(
        "journal {}",
        json(&Value::String(
            journal
                .borrow()
                .build_prompt_section(&AgentPhase::Executing)
        ))
    ));
    let waiting = waiting_person_of(&chat_work, Some(&format!("task-{seq}"))).unwrap();
    trace.raw(&format!(
        "waiting {}",
        json(&waiting.map_or(Value::Null, |p| object(vec![(
            "userId",
            p.user_id.map(|u| s(&u))
        )])))
    ));
    if let Some(collector) = &collector {
        let summary = collector.borrow().verifier_summary.clone();
        let line = summary.map_or("undefined".to_owned(), |t| json(&Value::String(t)));
        trace.raw(&format!("collector {line}"));
    }
    trace.take()
}

#[test]
fn dispatch_worlds_replay() {
    let project = tempfile::tempdir().unwrap();
    let root = sb_log::node_fs::canonicalize(project.path()).unwrap();
    std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    std::fs::write(root.join("Assets/Scripts/Game.cs"), "class Game {}").unwrap();
    let root = root.to_string_lossy().into_owned();

    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-engine/W7-ENG2/dispatch.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_ENG2") {
        paths.push(PathBuf::from(dir).join("dispatch.json"));
    }
    start_logger();
    for path in paths {
        sb_turn::agents::orchestrator_intervention_pipeline::review::verifier::reset_visibility_review_unavailable();
        let report = assert_replay(&path, |case| {
            let root = root.clone();
            let spec = case.input.clone();
            let out = sb_rt::run(async move {
                sb_rt::use_virtual_time();
                drive(spec, root).await
            })
            .unwrap();
            Outcome::Ok(out)
        });
        println!("{}: {report}", path.display());
    }
}
