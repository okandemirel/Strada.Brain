//! Replays `routing.ts`: supervisor routing, the consensus reviewer, the role prompt, usage
//! accounting, the chosen provider of a run and the autonomy bundle.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, ToolResult,
};
use sb_contracts::agents::providers::provider_core_interface::{
    StreamCallback, StructuredStreamCallback,
};
use sb_contracts::agents::providers::provider_interface::*;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::*;
use sb_replay::{Case, Outcome, to_number};
use sb_turn::agents::orchestrator_autonomy_tracker::*;
use sb_turn::agents::orchestrator_supervisor_routing::*;
use sb_turn::agents::providers::selection::chosen_provider::*;

type Provider = Rc<dyn IAIProvider>;

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn quoted(t: &str) -> String {
    json(&s(t))
}

fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn null_or(v: Option<Value>) -> Value {
    v.unwrap_or(Value::Null)
}

fn str_or_null(v: Option<&str>) -> Value {
    null_or(v.map(s))
}

fn number_or_null(v: Option<f64>) -> Value {
    null_or(v.map(Value::Number))
}

struct Trace {
    lines: RefCell<Vec<String>>,
    logs: Logs,
}

impl Trace {
    fn push(&self, line: impl Into<String>) {
        for log in self.logs.take() {
            self.lines.borrow_mut().push(format!("log {log}"));
        }
        self.lines.borrow_mut().push(line.into());
    }

    fn value(&self) -> Value {
        array(self.lines.borrow().iter().map(|l| s(l.as_str())))
    }
}

// ─── providers ───────────────────────────────────────────────────────────────

struct Scripted {
    spec: Value,
    trace: Rc<Trace>,
}

impl Scripted {
    fn answer(&self, method: &str, system: &JsString) -> Result<ProviderResponse, AppError> {
        let id = string(&self.spec, "id");
        self.trace
            .push(format!("{method} {id} {}", system.to_string_lossy()));
        Ok(ProviderResponse {
            text: id.as_str().into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        string(&self.spec, "name")
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 1.0,
            streaming: flag(&self.spec, "streaming") == Some(true),
            structured_streaming: false,
            tool_calling: true,
            vision: flag(&self.spec, "vision") == Some(true),
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer("chat", system_prompt)
    }

    fn health_check(&self) -> Option<sb_contracts::LocalFuture<'_, Result<bool, AppError>>> {
        let health = flag(&self.spec, "health")?;
        Some(Box::pin(async move {
            self.trace
                .push(format!("healthCheck {}", string(&self.spec, "id")));
            Ok(health)
        }))
    }

    fn list_models(&self) -> Option<sb_contracts::LocalFuture<'_, Result<Vec<String>, AppError>>> {
        self.spec.get("models")?;
        Some(Box::pin(async move {
            self.trace
                .push(format!("listModels {}", string(&self.spec, "id")));
            Ok(texts(&self.spec, "models")
                .iter()
                .map(JsString::to_string_lossy)
                .collect())
        }))
    }

    fn provider_count(&self) -> Option<usize> {
        self.spec.get("count").map(|n| to_number(n) as usize)
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        if flag(&self.spec, "hasStream") == Some(true) {
            Some(self)
        } else {
            None
        }
    }

    fn as_structured_streaming(self: Rc<Self>) -> Option<Rc<dyn IStructuredStreamingProvider>> {
        if flag(&self.spec, "hasStructured") == Some(true) {
            Some(self)
        } else {
            None
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Scripted {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer("chatStream", system_prompt)
    }
}

#[async_trait::async_trait(?Send)]
impl IStructuredStreamingProvider for Scripted {
    async fn chat_stream_structured(
        &self,
        system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StructuredStreamCallback,
    ) -> Result<ProviderResponse, AppError> {
        self.answer("chatStreamStructured", system_prompt)
    }
}

fn scripted(spec: &Value, trace: &Rc<Trace>) -> Provider {
    Rc::new(Scripted {
        spec: spec.clone(),
        trace: Rc::clone(trace),
    })
}

fn stub(id: &str, name: &str, trace: &Rc<Trace>) -> Provider {
    scripted(
        &of(vec![("id", Some(s(id))), ("name", Some(s(name)))]),
        trace,
    )
}

async fn use_provider(provider: Provider, ops: &[String], trace: &Rc<Trace>) {
    for op in ops {
        let system: JsString = "s".into();
        let got = match op.as_str() {
            "describe" => {
                let streaming = Rc::clone(&provider).as_streaming().is_some();
                let structured = Rc::clone(&provider).as_structured_streaming().is_some();
                trace.push(format!(
                    "is {} {} {} stream={streaming} structured={structured} health={} models={}",
                    provider.name(),
                    provider.capabilities().streaming,
                    provider
                        .provider_count()
                        .map_or_else(|| "-".to_owned(), |n| n.to_string()),
                    provider.health_check().is_some(),
                    provider.list_models().is_some()
                ));
                continue;
            }
            "chat" => provider
                .chat(&system, Vec::new(), Vec::new(), None)
                .await
                .map(|r| r.text.to_string_lossy()),
            "chatStream" => match Rc::clone(&provider).as_streaming() {
                Some(p) => p
                    .chat_stream(&system, Vec::new(), Vec::new(), Rc::new(|_| {}), None)
                    .await
                    .map(|r| r.text.to_string_lossy()),
                None => continue,
            },
            "structured" => match Rc::clone(&provider).as_structured_streaming() {
                Some(p) => p
                    .chat_stream_structured(&system, Vec::new(), Vec::new(), Rc::new(|_| {}))
                    .await
                    .map(|r| r.text.to_string_lossy()),
                None => continue,
            },
            "health" => match provider.health_check() {
                Some(check) => check.await.map(|b| b.to_string()),
                None => continue,
            },
            "models" => match provider.list_models() {
                Some(list) => list.await.map(|m| json(&strings(&m))),
                None => continue,
            },
            other => panic!("unknown use {other}"),
        };
        match got {
            Ok(got) => trace.push(format!("got {got}")),
            Err(e) => trace.push(format!("threw {}", e.message)),
        }
    }
}

// ─── the manager and the selector ────────────────────────────────────────────

struct Manager {
    spec: Value,
    trace: Rc<Trace>,
}

impl Manager {
    fn info(&self, key: &str) -> Option<ActiveInfo> {
        self.trace.push(format!("getActiveInfo {}", quoted(key)));
        self.spec.get("info").map(|i| ActiveInfo {
            provider_name: text(i, "providerName"),
            model: text(i, "model"),
            selection_mode: text(i, "selectionMode"),
        })
    }

    fn listed(&self, key: &str) -> Vec<AvailableProvider> {
        list(&self.spec, key)
            .iter()
            .map(|a| AvailableProvider {
                name: string(a, "name"),
                default_model: text(a, "defaultModel"),
            })
            .collect()
    }

    fn known(&self, name: &str) -> bool {
        texts(&self.spec, "known")
            .iter()
            .any(|k| k.to_string_lossy() == name)
    }
}

fn order_json(order: Option<&[String]>) -> String {
    order.map_or_else(|| "null".to_owned(), |o| json(&strings(o)))
}

/// The manager of the chosen-provider cases.
struct Boot(Manager);

impl PickedProviders for Boot {
    fn chooses_models(&self) -> Option<bool> {
        flag(&self.0.spec, "choosesModels")
    }
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self.0.info(key))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.0.trace.push("listAvailable");
        Ok(self.0.listed("listed"))
    }
    fn can_build_picked(&self) -> bool {
        flag(&self.0.spec, "canBuild") == Some(true)
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Provider>, AppError> {
        // A manager without `buildPickedProvider`.
        if !self.can_build_picked() {
            return Ok(None);
        }
        self.0.trace.push(format!(
            "build {} {} from {} {} order={}",
            pick.seat,
            pick.model,
            baseline.seat,
            baseline.model,
            order_json(order)
        ));
        Ok((flag(&self.0.spec, "buildNull") != Some(true))
            .then(|| scripted(self.0.spec.get("built").unwrap(), &self.0.trace)))
    }
}

impl BootProviders for Boot {
    fn get_provider(&self, chat: &str) -> Result<Provider, AppError> {
        self.0.trace.push(format!("getProvider {}", quoted(chat)));
        Ok(scripted(self.0.spec.get("own").unwrap(), &self.0.trace))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        self.0
            .trace
            .push(format!("byName {name} {}", model.unwrap_or("-")));
        Ok((flag(&self.0.spec, "byName") == Some(true))
            .then(|| scripted(self.0.spec.get("named").unwrap(), &self.0.trace)))
    }
}

impl VisionProviders for Boot {
    fn get_vision_provider(&self) -> Result<Option<VisionSeat>, AppError> {
        let Some(vision) = self.0.spec.get("vision") else {
            return Ok(None);
        };
        self.0.trace.push("getVision");
        Ok(Some(VisionSeat {
            provider: scripted(self.0.spec.get("own").unwrap(), &self.0.trace),
            name: string(vision, "name"),
            model: text(vision, "model"),
        }))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        self.0
            .trace
            .push(format!("primary {name} {}", model.unwrap_or("-")));
        Ok(flag(&self.0.spec, "primarySees").map(|sees| {
            let mut built = object_of(&self.0.spec, "built");
            built.insert("vision", Value::Bool(sees));
            scripted(&Value::Object(built), &self.0.trace)
        }))
    }
}

struct Chooser {
    picks: Vec<Value>,
    turn: Cell<usize>,
    trace: Rc<Trace>,
}

impl ModelChooser for Chooser {
    fn choose(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.trace.push(format!(
            "choose {} {} {} {} vision={}",
            r.kind.as_str(),
            match r.role {
                ChoiceRole::Worker => "worker",
                _ => "unmeasured",
            },
            r.baseline.seat,
            r.baseline.model,
            r.vision.map_or_else(|| "-".to_owned(), |v| v.to_string())
        ));
        let p = &self.picks[self.turn.get() % self.picks.len()];
        self.turn.set(self.turn.get() + 1);
        Ok(matches!(p, Value::Object(_)).then(|| ModelPick {
            seat: string(p, "seat"),
            model: string(p, "model"),
            newcomer: false,
            account_listed_model: false,
            why: string(p, "why"),
            label: None,
            n: None,
            ..ModelPick::default()
        }))
    }
    fn trial(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.trace.push(format!("trial {}", r.kind.as_str()));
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
        self.trace.push("stands");
        Ok(true)
    }
}

fn decision_line(d: &RoutingDecision) -> String {
    json(&array([
        s(d.provider.as_str()),
        str_or_null(d.model.as_deref()),
        s(d.reason.as_str()),
        s(d.task.r#type.as_str()),
        str_or_null(d.identity_key.as_deref()),
    ]))
}

type Remove = Box<dyn Fn()>;

/// The selector installed for a case; the result removes it.
fn selector(spec: &Value, trace: &Rc<Trace>) -> Option<Remove> {
    let picks = list(spec.get("selector")?, "picks").to_vec();
    let decided = Rc::clone(trace);
    let selector = Rc::new(ModelSelector::new(
        Rc::new(Chooser {
            picks,
            turn: Cell::new(0),
            trace: Rc::clone(trace),
        }),
        Box::new(move |d| {
            decided.push(format!("decision {}", decision_line(&d)));
            Ok(())
        }),
        Rc::new(|| 1_800_000_000_000.0),
    ));
    Some(install_model_selector(selector))
}

fn workload(name: &str) -> WorkloadType {
    match name {
        "implementation" => WorkloadType::Implementation,
        "analysis" => WorkloadType::Analysis,
        "planning" => WorkloadType::Planning,
        other => panic!("unknown kind {other}"),
    }
}

async fn chosen(v: Value, trace: Rc<Trace>) {
    let installed = selector(&v, &trace);
    let manager = Rc::new(Boot(Manager {
        spec: v.clone(),
        trace: Rc::clone(&trace),
    }));
    let kind = workload(&string(&v, "kind"));
    let ops: Vec<String> = texts(&v, "ops")
        .iter()
        .map(JsString::to_string_lossy)
        .collect();
    let result: Result<Option<Provider>, AppError> = match string(&v, "fn").as_str() {
        "chosen" => chosen_provider(manager.clone(), kind).map(Some),
        "tier" => chosen_tier_provider(
            manager.as_ref(),
            &string(&v, "spec"),
            flag(&v, "pinned") == Some(true),
            kind,
        )
        .map(Some),
        "vision" => chosen_vision_provider(manager.clone()).map(|found| {
            trace.push(format!(
                "vision {} {}",
                found.as_ref().map_or("-", |f| f.name.as_str()),
                found
                    .as_ref()
                    .and_then(|f| f.model.as_deref())
                    .unwrap_or("-")
            ));
            found.map(|f| f.provider)
        }),
        _ => {
            if let Some(a) = v.get("assigned") {
                let pick = a.get("pick").unwrap();
                assign_run(
                    &string(a, "run"),
                    Substitution {
                        pick: ModelPick {
                            seat: string(pick, "seat"),
                            model: string(pick, "model"),
                            why: string(pick, "why"),
                            ..ModelPick::default()
                        },
                        baseline: SeatModel {
                            seat: "openai".to_owned(),
                            model: "m0".to_owned(),
                        },
                        assigned: false,
                    },
                );
            }
            assigned_run_provider(
                manager.as_ref(),
                text(&v, "run").as_deref(),
                &string(&v, "seat"),
                text(&v, "model").as_deref(),
            )
            .map(|found| {
                let line = found.as_ref().map_or_else(
                    || "-".to_owned(),
                    |(_, sub)| {
                        json(&array([
                            s(sub.pick.seat.as_str()),
                            s(sub.pick.model.as_str()),
                            of(vec![
                                ("seat", Some(s(sub.baseline.seat.as_str()))),
                                ("model", Some(s(sub.baseline.model.as_str()))),
                            ]),
                            Value::Bool(sub.assigned),
                        ]))
                    },
                );
                trace.push(format!("assigned {line}"));
                found.map(|(provider, _)| provider)
            })
        }
    };
    match result {
        Ok(Some(provider)) => use_provider(provider, &ops, &trace).await,
        Ok(None) => trace.push("none"),
        Err(e) => trace.push(format!("threw {}", e.message)),
    }
    if let Some(remove) = installed {
        remove();
    }
    trace.push("end");
}

include!("common/routing_world.rs");

fn bundle(v: &Value, dirs: &(sb_replay::TempDir, sb_replay::TempDir)) -> Value {
    let logs = Logs::new();
    let project = match string(v, "project").as_str() {
        "dotnet" => Some(dirs.0.path()),
        "plain" => Some(dirs.1.path()),
        _ => None,
    };
    let world = v.get("world");
    let mut bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        prompt: js(v, "prompt").unwrap_or_default(),
        iteration_budget: num(v, "budget").unwrap(),
        project_path: project.clone(),
        project_world_summary: world.and_then(|w| js(w, "summary")),
        project_world_fingerprint: world.and_then(|w| js(w, "fingerprint")),
        include_control_loop_tracker: flag(v, "loop") == Some(true),
        conformance_enabled: flag(v, "enabled"),
        strada_deps: (flag(v, "core") == Some(true)).then(|| {
            sb_config::config::strada_deps::StradaDepsStatus {
                core_installed: true,
                modules_installed: false,
                mcp_installed: false,
                warnings: Vec::new(),
                ..Default::default()
            }
        }),
        ..Default::default()
    })
    .unwrap();
    let lines: Vec<String> = logs
        .take()
        .iter()
        .map(|l| match &project {
            Some(p) => sb_replay::mask_root(l, p, "<project>"),
            None => l.clone(),
        })
        .collect();
    for path in texts(v, "writes") {
        let mut input = Object::new();
        input.insert("path", Value::String(path));
        bundle.task_planner.track_tool_call(
            "file_write",
            false,
            Some(&input),
            Some(&"ok".into()),
            None,
        );
        bundle
            .self_verification
            .track(
                "file_write",
                &input,
                &ToolResult {
                    tool_call_id: "c".into(),
                    content: "ok".into(),
                    is_error: None,
                    metadata: None,
                },
            )
            .unwrap();
    }
    of(vec![
        ("logs", Some(strings(&lines))),
        (
            "tracker",
            Some(Value::Bool(bundle.control_loop_tracker.is_some())),
        ),
        (
            "planner",
            Some(Value::String(bundle.task_planner.get_state_injection())),
        ),
        (
            "verification",
            Some(Value::Bool(bundle.self_verification.needs_verification())),
        ),
        (
            "journal",
            Some(Value::String(
                bundle
                    .execution_journal
                    .build_prompt_section(&sb_contracts::agents::agent_state::AgentPhase::Planning),
            )),
        ),
        (
            "conformance",
            Some(null_or(
                bundle
                    .strada_conformance
                    .get_prompt()
                    .unwrap()
                    .map(|p| s(p.as_str())),
            )),
        ),
    ])
}

fn run(case: &Case, dirs: &(sb_replay::TempDir, sb_replay::TempDir)) -> Value {
    let v = decode(&case.input);
    match case.op.as_str() {
        "chosen" | "routing" => {
            let routing = case.op == "routing";
            sb_rt::run(async move {
                let trace = Rc::new(Trace {
                    lines: RefCell::default(),
                    logs: Logs::new(),
                });
                if routing {
                    supervisor(v, trace).await
                } else {
                    chosen(v, Rc::clone(&trace)).await;
                    trace.value()
                }
            })
            .unwrap()
        }
        "conformance" => Value::Bool(conformance_applies_to(
            text(&v, "policy").as_deref(),
            flag(&v, "configured"),
        )),
        "bundle" => bundle(&v, dirs),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn the_recorded_routing_replays_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/routing.log", logs.path())).unwrap();
    let dirs = (
        sb_replay::TempDir::new().unwrap(),
        sb_replay::TempDir::new().unwrap(),
    );
    std::fs::write(dirs.0.join("a.sln"), "").unwrap();
    std::fs::create_dir(dirs.1.join("Assets")).unwrap();
    replay_named("routing", |case| Outcome::Ok(run(case, &dirs)));
}
