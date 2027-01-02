//! Replays `turns.ts`: chosen provider, chat write gate, tool tracking and consensus, driven by
//! a script. The request sequence, the questions and the collaborator calls must match.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_kernel::agent_core::routing::consensus_manager::VerifyParams;
use sb_memory::memory::unified::user_profile_store::AutonomousDefaultOptions;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::*;
use sb_records::tasks::chat_work_store::ChatWorkStore;
use sb_replay::{Outcome, TempDir};
use sb_turn::agents::orchestrator_autonomy_tracker::*;
use sb_turn::agents::orchestrator_consensus::*;
use sb_turn::agents::orchestrator_loop_utils::*;
use sb_turn::agents::orchestrator_supervisor_routing::{SupervisorAssignment, SupervisorRole};
use sb_turn::agents::orchestrator_tool_execution::*;
use sb_turn::agents::orchestrator_write_gate::*;
use sb_turn::agents::providers::selection::chosen_provider::*;

type Provider = Rc<dyn IAIProvider>;

const PATHS: [&str; 5] = [
    "a.txt",
    "Assets/A.cs",
    "Assets/B.cs",
    "new/c.txt",
    "kept.txt",
];
const WRITES: [&str; 6] = [
    "file_write",
    "file_edit",
    "file_delete",
    "shell_exec",
    "git_push",
    "dotnet_build",
];

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn js_value(v: &JsString) -> Value {
    Value::String(v.clone())
}

struct Trace {
    lines: RefCell<Vec<String>>,
    logs: Logs,
    /// The longer path first.
    root: String,
    base: String,
}

impl Trace {
    fn mask(&self, line: &str) -> String {
        let line = sb_replay::mask_root(line, &self.root, "<root>");
        sb_replay::mask_root(&line, &self.base, "<base>")
    }

    fn push(&self, line: impl AsRef<str>) {
        for log in self.logs.take() {
            let log = self.mask(&format!("log {log}"));
            self.lines.borrow_mut().push(log);
        }
        let line = self.mask(line.as_ref());
        self.lines.borrow_mut().push(line);
    }
}

// ─── the providers ───────────────────────────────────────────────────────────

struct Script {
    spec: Value,
    answered: Cell<usize>,
    trace: Rc<Trace>,
}

fn message(m: &ConversationMessage) -> Value {
    match m {
        ConversationMessage::Assistant(a) => array([
            s("assistant"),
            js_value(&a.content),
            array(
                a.tool_calls
                    .iter()
                    .flatten()
                    .map(|c| array([c.id.clone(), s(c.name.as_str()), c.input.clone()])),
            ),
        ]),
        ConversationMessage::User(u) => match &u.content {
            UserContent::Text(text) => array([s("user"), js_value(text)]),
            UserContent::Blocks(blocks) => array([
                s("user"),
                array(blocks.iter().map(|b| match b {
                    MessageContent::Text { text } => array([s("text"), js_value(text)]),
                    MessageContent::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } => array([
                        s("tool_result"),
                        tool_use_id.clone(),
                        js_value(content),
                        is_error.map_or(Value::Null, Value::Bool),
                    ]),
                    other => panic!("unexpected block {other:?}"),
                })),
            ]),
        },
    }
}

struct Scripted {
    id: String,
    script: Rc<Script>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        self.id.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 1.0,
            tool_calling: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let script = &self.script;
        script.trace.push(format!(
            "chat {} {} {}",
            self.id,
            json(&js_value(system_prompt)),
            json(&array(messages.iter().map(message)))
        ));
        let steps = list(&script.spec, "script");
        let step = &steps[script.answered.get().min(steps.len() - 1)];
        script.answered.set(script.answered.get() + 1);
        let tool_calls: Vec<ToolCall> = list(step, "calls").iter().map(tool_call).collect();
        let stop_reason = if tool_calls.is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        };
        Ok(ProviderResponse {
            text: js(step, "text").unwrap(),
            tool_calls,
            stop_reason,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Manager(Rc<Script>);

impl Manager {
    fn scripted(&self, id: &str) -> Provider {
        Rc::new(Scripted {
            id: id.to_owned(),
            script: Rc::clone(&self.0),
        })
    }
}

impl PickedProviders for Manager {
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.0
            .trace
            .push(format!("getActiveInfo {}", json(&s(key))));
        Ok(Some(ActiveInfo {
            provider_name: Some("openai".to_owned()),
            model: Some("m1".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok([("openai", "m1"), ("claude", "m2")]
            .map(|(name, model)| AvailableProvider {
                name: name.to_owned(),
                default_model: Some(model.to_owned()),
            })
            .to_vec())
    }
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        _baseline: &SeatModel,
        _order: Option<&[String]>,
    ) -> Result<Option<Provider>, AppError> {
        self.0
            .trace
            .push(format!("build {} {}", pick.seat, pick.model));
        Ok(Some(
            self.scripted(&format!("{}:{}", pick.seat, pick.model)),
        ))
    }
}

impl BootProviders for Manager {
    fn get_provider(&self, chat: &str) -> Result<Provider, AppError> {
        self.0.trace.push(format!("getProvider {}", json(&s(chat))));
        Ok(self.scripted("own"))
    }
    fn get_provider_by_name(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(None)
    }
}

struct Chooser(Value);

impl ModelChooser for Chooser {
    fn choose(&self, _r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(Some(ModelPick {
            seat: string(&self.0, "seat"),
            model: string(&self.0, "model"),
            why: string(&self.0, "why"),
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
            label: "good".to_owned(),
            n: 3.0,
            price: None,
        })
    }
    fn stands(&self, _pick: Option<&ModelPick>, _baseline: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

// ─── the chat ────────────────────────────────────────────────────────────────

struct Chan {
    spec: Value,
    asked: Cell<usize>,
    trace: Rc<Trace>,
}

impl Channel for Chan {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        if flag(&self.spec, "interactive") == Some(true) {
            Some(self)
        } else {
            None
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Chan {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let line = array([
            s(req.chat_id.as_str()),
            req.user_id.map_or(Value::Null, |u| s(u.as_str())),
            Value::String(req.question),
            array(req.options.into_iter().map(Value::String)),
            req.details.unwrap_or(Value::Null),
        ]);
        self.trace.push(format!("ask {}", json(&line)));
        let answers = texts(&self.spec, "answers");
        let asked = self.asked.get();
        self.asked.set(asked + 1);
        Ok(answers
            .get(asked % answers.len().max(1))
            .cloned()
            .unwrap_or_else(|| "Yes".into()))
    }
}

struct Policy(Rc<Trace>);

impl AutonomyPolicy for Policy {
    fn is_autonomous_active(&self, chat_id: &str, _user_id: Option<&str>) -> bool {
        self.0.push(format!("policy {chat_id}"));
        false
    }
}

struct Consult {
    spec: Value,
    trace: Rc<Trace>,
}

impl Consulting for Consult {
    fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        count: f64,
    ) -> ConsensusStrategy {
        self.trace.push(format!(
            "shouldConsult {confidence} {} {count}",
            task.r#type.as_str()
        ));
        ConsensusStrategy::parse(&string(&self.spec, "strategy")).unwrap()
    }

    fn verify(self: Rc<Self>, p: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        self.trace.push(format!(
            "verify {} {} {}",
            p.original_provider,
            json(&js_value(&p.prompt)),
            json(&js_value(p.original_output.text.as_ref().unwrap()))
        ));
        let result = ConsensusResult {
            agreed: flag(&self.spec, "agreed").unwrap(),
            strategy: ConsensusStrategy::parse(&string(&self.spec, "strategy")).unwrap(),
            original_provider: p.original_provider,
            review_provider: None,
            reasoning: js(&self.spec, "reasoning"),
            usages: None,
            unanswered: None,
        };
        Box::pin(async move { result })
    }
}

fn dump(store: &(sb_sqlite::Db, sb_sqlite::Handle), trace: &Trace) {
    for table in [
        "chat_task",
        "chat_lineage",
        "chat_trust",
        "chat_task_use",
        "chat_trust_path",
    ] {
        let sql = format!("SELECT * FROM {table} ORDER BY rowid");
        let rows = store
            .0
            .with(&store.1, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap();
        for row in rows {
            trace.push(format!("{table} {}", json(&Value::Object(row))));
        }
    }
}

/// What running an allowed tool gives back; a write really changes the temporary project.
fn execute(root: &str, spec: &Value, run: &mut usize, call: &ToolCall) -> (JsString, bool) {
    let out = list(spec, "outputs").get(*run % list(spec, "outputs").len().max(1));
    *run += 1;
    let content = out.map_or_else(|| "ok".into(), |o| js(o, "content").unwrap());
    let is_error = out.is_some_and(|o| flag(o, "isError") == Some(true));
    if !is_error {
        let input = |key: &str| {
            call.input
                .get(key)
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
                .unwrap()
        };
        if call.name == "file_write" {
            let file = std::path::Path::new(root).join(input("path"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, input("content")).unwrap();
        } else if call.name == "file_delete" {
            std::fs::remove_file(format!("{root}/{}", input("path"))).unwrap_or_default();
        }
    }
    (content, is_error)
}

async fn turns(spec: Value) -> Value {
    let temp = TempDir::new().unwrap();
    let base = temp.path();
    // As the gate's `realpath` names it, with the system's separator.
    let root = sb_js::path::join(&[&base, "project"]);
    std::fs::create_dir(&root).unwrap();
    for file in list(&spec, "files") {
        let pair = file.as_array().unwrap();
        let path = std::path::Path::new(&root).join(pair[0].as_str().unwrap().to_string_lossy());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, pair[1].as_str().unwrap().to_string_lossy()).unwrap();
    }
    let trace = Rc::new(Trace {
        lines: RefCell::default(),
        logs: Logs::new(),
        root: root.clone(),
        base,
    });
    let db = sb_sqlite::Db::spawn().unwrap();
    let connection = db.open(":memory:").unwrap();
    db.with(&connection, |c| {
        sb_sqlite::exec(c, "CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT)")
    })
    .unwrap();
    let store = Rc::new(ChatWorkStore::new(db.clone(), connection.clone()).unwrap());
    let tables = (db, connection);
    let chat_work: ChatWork = {
        let store = Rc::clone(&store);
        Rc::new(move || Ok(Rc::clone(&store)))
    };
    let uuids = Cell::new(0);
    let host = ChatWriteHost {
        channel: Rc::new(Chan {
            spec: spec.clone(),
            asked: Cell::new(0),
            trace: Rc::clone(&trace),
        }),
        can_request_confirmation: None,
        dm_policy: Rc::new(Policy(Rc::clone(&trace))),
        profiles: None,
        autonomous_default: AutonomousDefaultOptions {
            enabled: false,
            hours: 24.0,
            now: None,
        },
        require_confirmation: flag(&spec, "requireConfirmation").unwrap(),
        source_project_path: root.clone(),
        chat_work: Rc::clone(&chat_work),
        random_uuid: Rc::new(move || {
            uuids.set(uuids.get() + 1);
            format!("uuid-{}", uuids.get())
        }),
    };
    let script = Rc::new(Script {
        spec: spec.clone(),
        answered: Cell::new(0),
        trace: Rc::clone(&trace),
    });
    let remove = spec.get("picked").map(|picked| {
        let decided = Rc::clone(&trace);
        install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(Chooser(picked.clone())),
            Box::new(move |d: RoutingDecision| {
                let line = array([
                    s(d.provider.as_str()),
                    d.model.as_deref().map_or(Value::Null, s),
                    s(d.reason.as_str()),
                ]);
                decided.push(format!("decision {}", json(&line)));
                Ok(())
            }),
            Rc::new(|| 1_800_000_000_000.0),
        )))
    });
    let prompt = js(&spec, "prompt").unwrap();
    let bundle = Rc::new(RefCell::new(
        create_autonomy_bundle(CreateAutonomyBundleParams {
            prompt: prompt.clone(),
            iteration_budget: 20.0,
            project_path: Some(root.clone()),
            ..Default::default()
        })
        .unwrap(),
    ));

    let inner = {
        let (spec, trace, bundle, host, root, tables, prompt) = (
            spec.clone(),
            Rc::clone(&trace),
            Rc::clone(&bundle),
            host.clone(),
            root.clone(),
            tables.clone(),
            prompt.clone(),
        );
        move || async move {
            let provider = chosen_provider(
                Rc::new(Manager(Rc::clone(&script))),
                WorkloadType::Implementation,
            )?;
            let mut messages = vec![ConversationMessage::User(UserMessage {
                content: UserContent::Text(prompt.clone()),
            })];
            let mut state = AgentState {
                phase: AgentPhase::Executing,
                ..create_initial_state(prompt.clone())
            };
            let mut ran_count = 0;
            for n in 0..8 {
                let response = provider
                    .chat(
                        &format!("turn {n}").into(),
                        messages.clone(),
                        Vec::new(),
                        None,
                    )
                    .await?;
                if response.tool_calls.is_empty() {
                    consensus(&spec, &trace, &prompt, &response, provider.name()).await;
                    break;
                }
                let mut results = Vec::new();
                for call in &response.tool_calls {
                    let ruling = rule_on_chat_write(ChatWriteCall {
                        mode: "interactive".to_owned(),
                        chat_id: "chat-1".to_owned(),
                        user_id: None,
                        run_id: Some("run-1".to_owned()),
                        tool_category: None,
                        tool_name: call.name.to_string(),
                        input: Value::Object(input_fields(&call.input).into_owned()),
                        dispatched: None,
                        is_write: Rc::new(|name: &str| WRITES.contains(&name)),
                        signal: None,
                        project_path: root.clone(),
                        host: host.clone(),
                    })
                    .await?;
                    let result = |content: JsString, is_error: bool| ToolResult {
                        tool_call_id: call.id.clone(),
                        content,
                        is_error: Some(is_error),
                        metadata: None,
                    };
                    if let Some(refusal) = ruling.as_ref().and_then(|r| r.refusal) {
                        trace.push(format!(
                            "refused {} {refusal}",
                            call.id.as_str().unwrap().to_string_lossy()
                        ));
                        results.push(result(refusal.into(), true));
                        continue;
                    }
                    let (content, is_error) = execute(&root, &spec, &mut ran_count, call);
                    let ran = ruling.and_then(|r| r.ran);
                    trace.push(format!(
                        "ran {} {} {} {}",
                        call.id.as_str().unwrap().to_string_lossy(),
                        call.name,
                        !is_error,
                        if ran.is_some() { "booked" } else { "-" }
                    ));
                    if let Some(ran) = ran {
                        ran(!is_error).await?;
                    }
                    results.push(result(content, is_error));
                }
                {
                    let emitted = Rc::clone(&trace);
                    let emit = move |_: &str,
                                     call: &ToolCall,
                                     result: &ToolResult,
                                     _: Option<
                        &sb_contracts::learning::error_signature::ErrorSignature,
                    >| {
                        emitted.push(format!(
                            "emit {} {}",
                            call.name,
                            json(&js_value(&result.content))
                        ));
                        Ok(())
                    };
                    let mut bundle = bundle.borrow_mut();
                    let bundle = &mut *bundle;
                    track_and_record_tool_results(ToolTrackingParams {
                        chat_id: "chat-1",
                        tool_calls: &response.tool_calls,
                        tool_results: &mut results,
                        task_planner: &mut bundle.task_planner,
                        self_verification: &mut bundle.self_verification,
                        strada_conformance: &mut bundle.strada_conformance,
                        error_recovery: &mut bundle.error_recovery,
                        execution_journal: &mut bundle.execution_journal,
                        agent_phase: state.phase,
                        provider_name: &provider.name(),
                        model_id: None,
                        emit_tool_result: &emit,
                        worker_collector: None,
                        workspace_id: None,
                    })?;
                }
                state = record_step_results_and_check_reflection(
                    &state,
                    &response.tool_calls,
                    &results,
                    5.0,
                )
                .unwrap()
                .agent_state;
                let blocks = build_tool_result_content_blocks(None, &state, &results, None, &[]);
                messages.push(ConversationMessage::Assistant(AssistantMessage {
                    content: response.text.clone(),
                    tool_calls: Some(response.tool_calls.clone()),
                    stop_reason: None,
                }));
                messages.push(ConversationMessage::User(UserMessage {
                    content: UserContent::Blocks(blocks),
                }));
            }
            dump(&tables, &trace);
            Ok::<(), AppError>(())
        }
    };
    let context = ChatWorkContext {
        chat_id: "chat-1".to_owned(),
        user_id: None,
        task_run_id: Some("run-1".to_owned()),
        identity_key: None,
        answering: true,
    };
    with_chat_work(&chat_work, host, context, inner)
        .unwrap()
        .await
        .unwrap();
    dump(&tables, &trace);
    {
        let bundle = bundle.borrow();
        let planner = bundle.task_planner.get_state_injection();
        trace.push(format!("planner {}", json(&js_value(&planner))));
        let journal = bundle
            .execution_journal
            .build_prompt_section(&AgentPhase::Executing);
        trace.push(format!("journal {}", json(&js_value(&journal))));
        trace.push(format!(
            "verification {}",
            bundle.self_verification.needs_verification()
        ));
    }
    for path in PATHS {
        let text = std::fs::read_to_string(format!("{root}/{path}")).ok();
        trace.push(format!(
            "file {path} {}",
            json(&text.map_or(Value::Null, |t| s(t.as_str())))
        ));
    }
    if let Some(remove) = remove {
        remove();
    }
    array(trace.lines.borrow().iter().map(|l| s(l.as_str())))
}

async fn consensus(
    spec: &Value,
    trace: &Rc<Trace>,
    prompt: &JsString,
    response: &ProviderResponse,
    provider_name: String,
) {
    let (traced, outcomes) = (Rc::clone(trace), Rc::clone(trace));
    let verdict = run_consensus_verification(ConsensusVerificationParams {
        consensus_manager: Rc::new(Consult {
            spec: spec.clone(),
            trace: Rc::clone(trace),
        }),
        available_provider_count: 2.0,
        task_class: TaskClassification {
            r#type: TaskType::CodeGeneration,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::High,
        },
        confidence: 0.5,
        original_output: OriginalOutput {
            text: Some(response.text.clone()),
            tool_calls: None,
        },
        original_provider_name: provider_name,
        prompt: prompt.clone(),
        review_assignment: Some(SupervisorAssignment {
            role: SupervisorRole::Reviewer,
            provider_name: "rev".to_owned(),
            model_id: Some("rm".to_owned()),
            provider: named("rev"),
            reason: "review".to_owned(),
            trace_source: None,
            assignment_version: None,
            catalog_version: None,
            served_by: None,
            substitution: None,
        }),
        chat_id: Some("chat-1".to_owned()),
        identity_key: "id-1".to_owned(),
        log_label: None,
        on_usage: None,
        record_execution_trace: Rc::new(move |p: ConsensusTraceCall<'_>| {
            traced.push(format!(
                "trace {} {} {}",
                p.phase.as_str(),
                p.source.as_str(),
                json(&s(p.reason))
            ));
        }),
        record_phase_outcome: Rc::new(move |p: ConsensusOutcomeCall<'_>| {
            outcomes.push(format!(
                "outcome {} {} {} {}",
                p.phase.as_str(),
                p.source.as_str(),
                p.status.as_str(),
                json(&js_value(&p.reason))
            ));
        }),
    })
    .await
    .unwrap();
    let line = verdict.map_or(Value::Null, |v| {
        array([
            Value::Bool(v.agreed),
            v.reasoning.map_or(Value::Null, Value::String),
        ])
    });
    trace.push(format!("verdict {}", json(&line)));
}

#[test]
fn the_recorded_turns_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/turns.log", logs.path())).unwrap();
    replay_named("turns", |case| {
        let spec = decode(&case.input);
        Outcome::Ok(sb_rt::run(async move { turns(spec).await }).unwrap())
    });
}
