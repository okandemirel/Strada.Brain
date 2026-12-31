//! The Rust half of `W7-ENG2/review.ts`: the shell command review and the visibility review.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason,
    StreamCallback, TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_engine::agent_core::engine::accounting::{AccountingDeps, MetricsRecording, PhaseRecorder};
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_engine::agent_core::engine::review::{
    EngineClassifier, ReviewDeps, ReviewShellOptions, review_shell_command_with_provider,
    run_visibility_review,
};
use sb_engine::agent_core::engine::synthesis::{EngineProviderManager, SynthesisDeps};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, ModelSelector, PickedProviders, install_model_selector,
};
use sb_replay::{Outcome, assert_replay};
use sb_session::agents::message::message;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, UsageHandler, VisibilityReviewParams,
};
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorRoutingContext, TaskClassifying,
};
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_values::common::cost_model::CacheableTokenUsage;
use sb_verify::agents::autonomy::completion_review::CompletionReviewEvidence;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineEvidence;

use crate::eng2_run_support::common_eng2::{
    array, flag, get, items, js_text, num, number, object, opt, some, strings, text,
};
use crate::eng2_run_support::common_w7t2::start_logger;

fn s(v: &str) -> Value {
    Value::String(v.into())
}

fn task(r#type: TaskType) -> TaskClassification {
    TaskClassification {
        r#type,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

struct World {
    spec: Value,
    lines: RefCell<Vec<Value>>,
    ticks: Cell<u32>,
}

impl World {
    fn push(&self, name: &str, value: Value) {
        let line = format!("{} {name} {}", self.ticks.get(), stringify(&value).unwrap());
        self.lines.borrow_mut().push(s(&line));
    }
    fn fails(&self, who: &str) -> bool {
        text(&self.spec, "fail").as_deref() == Some(who)
    }
    fn thrown(&self, who: &str) -> Result<(), AppError> {
        if self.fails(who) {
            return Err(AppError::new(format!("{who} broke")));
        }
        Ok(())
    }
    fn sink(self: &Rc<Self>, armed: &str, name: &'static str) -> Option<UsageHandler> {
        flag(&self.spec, armed).then(|| {
            let world = Rc::clone(self);
            Rc::new(move |u: TaskUsageEvent| {
                let mut row = vec![
                    s(&u.provider),
                    opt(u.model.as_deref().map(s)),
                    num(u.input_tokens),
                ];
                if name == "onUsage" {
                    row.push(num(u.output_tokens));
                }
                world.push(name, array(row));
                Ok(())
            }) as UsageHandler
        })
    }
}

#[derive(Clone)]
struct Provider(Rc<World>, &'static str);

impl Provider {
    fn answer(
        &self,
        how: &str,
        system: &JsString,
        messages: &[ConversationMessage],
        options: Option<&ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let sent = messages
            .iter()
            .map(|m| match m {
                ConversationMessage::User(u) => match &u.content {
                    UserContent::Text(t) => object(vec![
                        ("role", Some(s("user"))),
                        ("content", Some(Value::String(t.clone()))),
                    ]),
                    UserContent::Blocks(_) => panic!("a review sends text"),
                },
                ConversationMessage::Assistant(_) => panic!("a review sends one user message"),
            })
            .collect();
        assert!(options.is_none(), "a review passes no options");
        self.0.push(
            how,
            array(vec![
                s(self.1),
                Value::String(system.clone()),
                array(sent),
                Value::Null,
            ]),
        );
        self.0.thrown("provider")?;
        let spec = &self.0.spec;
        Ok(ProviderResponse {
            text: js_text(spec, "reply").unwrap(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: some(spec, "usage").map(|u| TokenUsage {
                input_tokens: number(u, "inputTokens").unwrap(),
                output_tokens: number(u, "outputTokens").unwrap(),
                total_tokens: number(u, "totalTokens").unwrap(),
                cache_read_input_tokens: number(u, "cacheReadInputTokens"),
                ..TokenUsage::default()
            }),
            served_by: some(spec, "served").map(|v| ProviderServedBy {
                provider: text(v, "provider").unwrap(),
                model: text(v, "model"),
            }),
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.1.to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: flag(&self.0.spec, "streams"),
            ..ProviderCapabilities::default()
        }
    }
    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer("chat", system, &messages, options.as_ref())
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        get(&self.0.spec, "streams")?;
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Provider {
    async fn chat_stream(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        for chunk in items(&self.0.spec, "chunks") {
            on_chunk(chunk.as_str().unwrap().clone());
        }
        self.answer("chatStream", system, &messages, options.as_ref())
    }
}

struct Manager(Rc<World>);
impl PickedProviders for Manager {
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.0.push("activeInfo", s(key));
        Ok(some(&self.0.spec, "active").map(|a| ActiveInfo {
            provider_name: text(a, "name"),
            model: text(a, "model"),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: "chain".to_owned(),
            default_model: Some("m-list".to_owned()),
        }])
    }
    fn can_build_picked(&self) -> bool {
        some(&self.0.spec, "picks").is_some()
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.0.push(
            "picked",
            array(vec![
                s(&pick.seat),
                s(&pick.model),
                object(vec![
                    ("seat", Some(s(&baseline.seat))),
                    ("model", Some(s(&baseline.model))),
                ]),
                opt(order.map(|o| array(o.iter().map(|p| s(p)).collect()))),
            ]),
        );
        let built = !flag(some(&self.0.spec, "picks").unwrap(), "unbuildable");
        Ok(built.then(|| Rc::new(Provider(Rc::clone(&self.0), "picked")) as Rc<dyn IAIProvider>))
    }
}
impl RoutingProviders for Manager {
    fn get_provider(&self, key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        self.0.push("getProvider", s(key));
        self.0.thrown("getProvider")?;
        Ok(Rc::new(Provider(Rc::clone(&self.0), "chain")))
    }
}
impl EngineProviderManager for Manager {}

struct Chooser(Rc<World>);
impl ModelChooser for Chooser {
    fn choose(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let role = match r.role {
            ChoiceRole::Worker => "worker",
            ChoiceRole::Unmeasured => "unmeasured",
        };
        self.0.push(
            "choose",
            array(vec![
                s(r.kind.as_str()),
                s(role),
                s(&r.baseline.seat),
                s(&r.baseline.model),
            ]),
        );
        let stands = flag(some(&self.0.spec, "picks").unwrap(), "stands");
        Ok((!stands).then(|| ModelPick {
            seat: "better".to_owned(),
            model: "m-better".to_owned(),
            why: "record".to_owned(),
            ..ModelPick::default()
        }))
    }
    fn trial(&self, _r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(None)
    }
    fn standing(
        &self,
        _kind: WorkloadType,
        _role: ChoiceRole,
        _model: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "strong".to_owned(),
            n: 9.0,
            price: Some(1.0),
        })
    }
    fn stands(&self, _p: Option<&ModelPick>, _b: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

struct Usage(Rc<World>);
impl UsageMetrics for Usage {
    fn record_token_usage(&self, input: f64, output: f64, provider: &str) {
        self.0
            .push("metrics", array(vec![num(input), num(output), s(provider)]));
    }
}
impl UsageRateLimiter for Usage {
    fn record_token_usage(&self, u: CacheableTokenUsage, provider: &str) -> Result<(), AppError> {
        self.0.push(
            "rate",
            array(vec![
                num(u.input_tokens),
                num(u.output_tokens),
                s(provider),
                opt(u.model.as_deref().map(s)),
                opt(u.cache_read_input_tokens.map(num)),
            ]),
        );
        self.0.thrown("rate")
    }
}

struct Router(Rc<World>);
impl PhaseRecorder for Router {
    fn record_execution_trace(&self, r: ExecutionTrace) -> Result<(), AppError> {
        self.0.push(
            "trace",
            array(vec![
                s(&r.provider),
                opt(r.model.as_deref().map(s)),
                s(r.role.as_str()),
                s(r.phase.as_str()),
                s(r.source.as_str()),
                s(&r.reason),
                opt(r.identity_key.as_deref().map(s)),
                opt(r.chat_id.as_deref().map(s)),
                opt(r.task_run_id.as_deref().map(s)),
                s(r.task.r#type.as_str()),
            ]),
        );
        self.0.thrown("trace")
    }
    fn record_phase_outcome(&self, r: PhaseOutcome) -> Result<(), AppError> {
        let telemetry = r.telemetry.as_ref().map(|t| {
            array(vec![
                opt(t.verifier_decision.map(|v| s(v.as_str()))),
                opt(t.phase_verdict.map(|v| s(v.as_str()))),
                opt(t.phase_verdict_score.map(num)),
                opt(t.retry_count.map(num)),
                opt(t.failure_fingerprint.as_deref().map(s)),
                opt(t.input_tokens.map(num)),
                opt(t.output_tokens.map(num)),
            ])
        });
        self.0.push(
            "outcome",
            array(vec![
                s(&r.provider),
                opt(r.model.as_deref().map(s)),
                s(r.role.as_str()),
                s(r.phase.as_str()),
                s(r.source.as_str()),
                s(r.status.as_str()),
                Value::String(r.reason.clone()),
                opt(r.identity_key.as_deref().map(s)),
                opt(telemetry),
                s(r.task.r#type.as_str()),
            ]),
        );
        if self.0.fails("outcome") || self.0.fails(r.status.as_str()) {
            return Err(AppError::new("outcome broke"));
        }
        Ok(())
    }
}

struct Classifier(Rc<World>);
impl TaskClassifying for Classifier {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        task(TaskType::CodeGeneration)
    }
}
impl EngineClassifier for Classifier {
    fn classify(&self, prompt: &str) -> TaskClassification {
        self.0.push("classify", s(prompt));
        task(TaskType::Analysis)
    }
    fn classify_tool_call(&self, _tool: &str) -> TaskClassification {
        task(TaskType::CodeGeneration)
    }
}

struct Deps(Rc<World>);
impl RoutingContextSource for Deps {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        SupervisorRoutingContext {
            provider_manager: Rc::new(Manager(Rc::clone(&self.0))),
            provider_router: None,
            model_intelligence: None,
            metrics: self.metrics(),
            rate_limiter: self.rate_limiter(),
            task_classifier: Rc::new(Classifier(Rc::clone(&self.0))),
            health: sb_providers::agents::providers::provider_health::ProviderHealthRegistry::new(
                Default::default(),
                Default::default(),
            ),
        }
    }
}
impl AccountingDeps for Deps {
    fn resolve_task_run_id(&self, chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        Some(match explicit {
            Some(run) => run.to_owned(),
            None => format!("run-of-{}", chat.unwrap()),
        })
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        Some(Rc::new(Router(Rc::clone(&self.0))))
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        Some(Rc::new(Usage(Rc::clone(&self.0))))
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        Some(Rc::new(Usage(Rc::clone(&self.0))))
    }
}
impl SynthesisDeps for Deps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        Rc::new(Manager(Rc::clone(&self.0)))
    }
}
impl ReviewDeps for Deps {
    fn system_prompt(&self) -> JsString {
        "SYSTEM".into()
    }
    fn task_classifier(&self) -> Rc<dyn EngineClassifier> {
        Rc::new(Classifier(Rc::clone(&self.0)))
    }
    fn on_usage(&self) -> Option<UsageHandler> {
        self.0.sink("ownSink", "depsUsage")
    }
    fn streaming_enabled(&self) -> Option<bool> {
        get(&self.0.spec, "streaming").and_then(Value::as_bool)
    }
}

async fn shell(world: &Rc<World>) -> Result<Value, AppError> {
    let spec = &world.spec;
    let options = some(spec, "options").unwrap();
    let mode = match text(spec, "mode").unwrap().as_str() {
        "interactive" => ToolExecutionMode::Interactive,
        "background" => ToolExecutionMode::Background,
        _ => ToolExecutionMode::Delegated,
    };
    let Some(Value::Object(input)) = get(spec, "input") else {
        panic!("no input");
    };
    let messages = some(options, "sessionMessages").map(|list| {
        list.as_array()
            .unwrap()
            .iter()
            .map(|m| message(&text(m, "role").unwrap(), m.get("content").unwrap().clone()))
            .collect()
    });
    let out = sb_rt::start(review_shell_command_with_provider(
        Rc::new(Deps(Rc::clone(world))),
        "chat-1".to_owned(),
        text(spec, "command").unwrap(),
        mode,
        ReviewShellOptions {
            user_id: text(options, "userId"),
            task_prompt: js_text(options, "taskPrompt"),
            session_messages: messages,
            on_usage: world.sink("sink", "onUsage"),
            project_path: text(options, "projectPath"),
            source_project_path: text(options, "sourceProjectPath"),
        },
        input.clone(),
    ))
    .await?;
    Ok(array(vec![
        Value::Bool(out.approved),
        out.reason.unwrap_or_else(|| s("<absent>")),
    ]))
}

async fn visibility(world: &Rc<World>) -> Result<Value, AppError> {
    let spec = &world.spec;
    let seat = |role: SupervisorRole| SupervisorAssignment {
        role,
        provider_name: format!("p-{}", role.as_str()),
        model_id: Some(format!("m-{}", role.as_str())),
        provider: Rc::new(Provider(Rc::clone(world), "chain")),
        reason: "because".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    };
    let work = task(TaskType::CodeGeneration);
    let e = some(spec, "evidence").unwrap();
    let count = |key| number(e, key).unwrap() as usize;
    let out = sb_rt::start(run_visibility_review(
        Rc::new(Deps(Rc::clone(world))),
        VisibilityReviewParams {
            chat_id: "chat-1".to_owned(),
            identity_key: "id-1".to_owned(),
            prompt: js_text(spec, "prompt").unwrap(),
            draft: js_text(spec, "draft").unwrap(),
            evidence: VerifierPipelineEvidence {
                review: CompletionReviewEvidence {
                    touched_files: strings(e, "touchedFiles"),
                    recent_failures: Vec::new(),
                    recent_failures_retried_ok: false,
                    recent_failure_answers: None,
                    recent_log_issues: Vec::new(),
                    recent_steps: strings(e, "recentSteps")
                        .iter()
                        .map(|l| l.as_str().into())
                        .collect(),
                    total_step_count: count("totalStepCount"),
                    inspection_step_count: count("inspectionStepCount"),
                    verification_step_count: count("verificationStepCount"),
                    mutation_step_count: count("mutationStepCount"),
                    verification_state: SelfVerification::new().get_state(),
                },
                task: work.into(),
                has_terminal_failure_report: false,
                conformance_required: false,
                consecutive_same_errors: 0,
                repeated_error_signature: None,
                verification_tooling: None,
                unverifiable_decision: None,
            },
            task: work,
            strategy: SupervisorExecutionStrategy {
                task: work,
                planner: seat(SupervisorRole::Planner),
                executor: seat(SupervisorRole::Executor),
                reviewer: seat(SupervisorRole::Reviewer),
                synthesizer: seat(SupervisorRole::Synthesizer),
                uses_multiple_providers: flag(spec, "several"),
                provider_pinned: false,
            },
            can_inspect_locally: flag(spec, "local"),
            usage_handler: world.sink("sink", "onUsage"),
        },
    ))
    .await?;
    let decision = out.decision.map(|d| {
        object(vec![
            ("decision", d.decision.map(|k| s(k.as_str()))),
            ("reason", d.reason.map(Value::String)),
            (
                "recommendedNextAction",
                d.recommended_next_action.map(Value::String),
            ),
        ])
    });
    Ok(array(vec![
        opt(decision),
        opt(out.usage.map(|u| num(u.total_tokens))),
    ]))
}

async fn drive(op: String, spec: Value) -> Value {
    let world = Rc::new(World {
        spec,
        lines: RefCell::default(),
        ticks: Cell::new(0),
    });
    let uninstall = some(&world.spec, "picks").map(|_| {
        install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(Chooser(Rc::clone(&world))),
            Box::new(|_| Ok(())),
            Rc::new(sb_rt::date_now),
        )))
    });
    let done = Rc::new(Cell::new(false));
    let (stop, counted) = (Rc::clone(&done), Rc::clone(&world));
    let spinner = async move {
        sb_rt::yield_now().await;
        while !stop.get() && counted.ticks.get() < 1000 {
            counted.ticks.set(counted.ticks.get() + 1);
            sb_rt::yield_now().await;
        }
    };
    let spinner = sb_rt::start(spinner);
    let result = if op == "shell" {
        shell(&world).await
    } else {
        visibility(&world).await
    };
    match result {
        Ok(value) => world.push("result", value),
        Err(e) => world.push("threw", array(vec![s(&e.name), s(&e.message)])),
    }
    done.set(true);
    spinner.await;
    if let Some(uninstall) = uninstall {
        uninstall();
    }
    Value::Array(world.lines.take())
}

pub fn replay(path: &std::path::Path) {
    start_logger();
    let report = assert_replay(path, |case| {
        let (op, spec) = (case.op.clone(), case.input.clone());
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                drive(op, spec).await
            })
            .unwrap(),
        )
    });
    drop(report);
}
