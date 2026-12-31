//! The order in which the original's tick does things, replayed: what it asks of its
//! collaborators against a chain of microtasks beside it, with sends, replies and the retriever
//! held open, over the real router, the real selector and the real retriever.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use agent_core_support::world::{flush, set_clock};
use agent_core_support::{made_task, mask};
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::learning::types::{Instinct, InstinctStats};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::agent_core::agent_core::{AgentCore, AgentCoreParts, MaterializingManager};
use sb_daemon::agent_core::agent_core_types::{
    BudgetRefUsage, BudgetTrackerRef, InstinctRetrieverRef, PartialAgentCoreConfig,
};
use sb_daemon::agent_core::agent_notifier::{
    AgentNotificationOptions, AgentNotifier, AgentNotifierConfig, NotifierMode,
};
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observation_types::{AgentObservation, ObservationSource, Observer};
use sb_daemon::agent_core::observers::git_state_observer::{GitRun, GitStateObserver};
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_js::JsString;
use sb_js::json::{Object, Value, parse_js};
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider as Seat, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_learning::agents::instinct_retriever::{
    InsightResult, InstinctRetriever, InstinctRetrieverOptions,
};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, ModelSelector, PickedProviders, install_model_selector,
};
use sb_replay::{Case, Outcome, TempDir, object};
use sb_rt::start;
use sb_sqlite::Db;

fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NONE: Value = Value::Undefined;
    value.get(key).unwrap_or(&NONE)
}

fn js(value: &Value, key: &str) -> JsString {
    member(value, key).as_str().cloned().unwrap_or_default()
}

fn string(value: &Value, key: &str) -> Option<String> {
    member(value, key).as_str().map(JsString::to_string_lossy)
}

fn num(value: &Value, key: &str) -> Option<f64> {
    member(value, key).as_number()
}

fn flag(value: &Value, key: &str) -> bool {
    member(value, key).as_bool() == Some(true)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    member(value, key).as_array().unwrap_or_default()
}

fn given(value: &Value, key: &str) -> bool {
    !matches!(member(value, key), Value::Undefined)
}

fn names(value: &Value) -> Vec<String> {
    list(value, "names")
        .iter()
        .map(|n| n.as_str().unwrap().to_string_lossy())
        .collect()
}

fn text(s: impl Into<JsString>) -> Value {
    Value::String(s.into())
}

fn or_null(s: Option<&str>) -> Value {
    s.map_or(Value::Null, text)
}

/// What a world wrote down, what it holds open and what it lets fail.
struct Desk {
    order: RefCell<Vec<Value>>,
    log: String,
    read: Cell<usize>,
    holding: RefCell<Vec<String>>,
    failing: RefCell<Vec<String>>,
    held: RefCell<HashMap<String, Vec<sb_rt::Task<()>>>>,
}

impl Desk {
    /// The lines logged since the last look come before what is noted now.
    fn hear_log(&self) {
        let all = std::fs::read(&self.log).unwrap_or_default();
        let new = String::from_utf8(all[self.read.get()..].to_vec()).unwrap();
        self.read.set(all.len());
        for line in new.lines() {
            let parsed = parse_js(&line.into()).unwrap();
            let mut entry = parsed.as_object().unwrap().clone();
            entry.remove("timestamp");
            entry.remove("service");
            let message = js(&parsed, "message").to_string_lossy();
            if ["Agent", "Instinct", "Model"]
                .iter()
                .any(|p| message.starts_with(p))
            {
                self.order.borrow_mut().push(Value::Object(entry));
            }
        }
    }

    fn note(&self, what: impl Into<Value>) {
        self.hear_log();
        self.order.borrow_mut().push(what.into());
    }

    fn gate(&self, name: &str) -> Option<sb_rt::Task<()>> {
        self.holding.borrow().iter().any(|n| n == name).then(|| {
            let open = sb_rt::Task::pending();
            let mut held = self.held.borrow_mut();
            held.entry(name.to_owned()).or_default().push(open.clone());
            open
        })
    }

    fn check(&self, name: &str) -> Result<(), AppError> {
        if self.failing.borrow().iter().any(|n| n == name) {
            return Err(AppError::new(format!("{name} is down")));
        }
        Ok(())
    }

    /// `const open = gate(name); if (open) await open; check(name);`
    async fn pass(&self, name: &str) -> Result<(), AppError> {
        if let Some(open) = self.gate(name) {
            open.await;
        }
        self.check(name)
    }
}

/// Forty microtasks beside what is measured.
async fn beside(desk: Rc<Desk>) {
    for i in 0..40 {
        sb_rt::yield_now().await;
        desk.note(f64::from(i));
    }
}

struct Queue(RefCell<Vec<Value>>);

impl Observer for Queue {
    fn name(&self) -> &str {
        "queue"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let source = |name: &str| match name {
            "git" => ObservationSource::Git,
            "test" => ObservationSource::Test,
            "trigger" => ObservationSource::Trigger,
            "build" => ObservationSource::Build,
            other => panic!("no source {other}"),
        };
        let mut queue = self.0.borrow_mut();
        Ok(queue
            .drain(..)
            .map(|v| AgentObservation {
                id: string(&v, "id").unwrap(),
                source: source(&string(&v, "source").unwrap()),
                priority: num(&v, "priority").unwrap(),
                summary: js(&v, "summary"),
                context: Object::new(),
                timestamp: sb_rt::date_now(),
                actionable: flag(&v, "actionable"),
            })
            .collect())
    }
}

struct Llm {
    name: String,
    desk: Rc<Desk>,
    reply: Rc<RefCell<JsString>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Llm {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let Some(ConversationMessage::User(message)) = messages.first() else {
            panic!("the prompt is the user's message")
        };
        let UserContent::Text(prompt) = &message.content else {
            panic!("the prompt is text")
        };
        let mark: Vec<u16> = "### Decision".encode_utf16().collect();
        let units = prompt.units();
        let end = units.windows(mark.len()).position(|w| w == mark).unwrap();
        self.desk.note(object([
            ("chat", text(self.name.as_str())),
            (
                "prompt",
                Value::String(JsString::from_units(units[..end].to_vec())),
            ),
        ]));
        let now = self.reply.borrow().clone();
        self.desk.pass("chat").await?;
        Ok(ProviderResponse {
            text: now,
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Tasks {
    desk: Rc<Desk>,
    known: RefCell<Vec<Task>>,
    foreground: Cell<f64>,
}

impl TaskControl for Tasks {
    fn submit(
        &self,
        _: String,
        _: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.desk.note(object([
            ("submit", text(prompt.as_str())),
            (
                "policy",
                or_null(options.unwrap().workspace_policy.as_deref()),
            ),
        ]));
        self.desk.check("submit")?;
        let mut known = self.known.borrow_mut();
        let title = sb_js::slice16(&prompt, 0, Some(40)).into_owned();
        let task = made_task(
            &format!("task_{}", known.len() + 1),
            title.as_str(),
            TaskStatus::Pending,
        );
        known.push(task.clone());
        Ok(task)
    }

    fn list_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        self.desk.note(text("list"));
        Ok(self.known.borrow().iter().rev().take(10).cloned().collect())
    }

    fn get_status(&self, id: String) -> Result<Option<Task>, AppError> {
        self.desk.note(text(format!("status {id}")));
        self.desk.check("status")?;
        Ok(self.known.borrow().iter().find(|t| t.id == id).cloned())
    }

    fn count_active_foreground_tasks(&self, _: &[String]) -> Option<Result<f64, AppError>> {
        self.desk.note(text("count"));
        Some(Ok(self.foreground.get()))
    }

    fn list_active_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        unreachable!("the loop does not list active tasks")
    }

    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        unreachable!("the loop does not list active tasks")
    }

    fn fail(&self, _: String, _: String) -> Result<(), AppError> {
        unreachable!("the loop fails no task")
    }
}

struct Chat(Rc<Desk>);

impl IChannelCore for Chat {
    fn name(&self) -> String {
        "test".to_owned()
    }
    fn is_healthy(&self) -> bool {
        true
    }
    fn connect<'a, 'b>(&'a self) -> LocalFuture<'b, Result<(), AppError>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async { Ok(()) })
    }
    fn disconnect<'a, 'b>(&'a self) -> LocalFuture<'b, Result<(), AppError>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async { Ok(()) })
    }
}

impl IChannelReceiver for Chat {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, chat_id: &str, said: &JsString) -> Result<(), AppError> {
        self.0.note(object([
            ("send", text(chat_id)),
            ("text", Value::String(said.clone())),
        ]));
        self.0.pass("send").await?;
        self.0.note(object([("sent", Value::String(said.clone()))]));
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        unreachable!("only plain text is sent")
    }
}

impl Channel for Chat {}
impl IChannelAdapter for Chat {}

struct Budget(Rc<Desk>);

impl BudgetTrackerRef for Budget {
    fn get_usage(&self) -> Result<BudgetRefUsage, AppError> {
        self.0.note(text("budget"));
        Ok(BudgetRefUsage {
            used_usd: 1.0,
            limit_usd: Some(10.0),
            pct: 0.1,
        })
    }
}

struct Retriever {
    desk: Rc<Desk>,
    insights: Vec<Value>,
}

impl InstinctRetrieverRef for Retriever {
    fn get_insights_for_task(
        &self,
        description: JsString,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        let desk = self.desk.clone();
        let whole = description.to_string_lossy();
        let found: Vec<Value> = self
            .insights
            .iter()
            .filter(|i| whole.contains(&string(i, "when").unwrap()))
            .cloned()
            .collect();
        Box::pin(async move {
            desk.note(object([("asked", Value::String(description))]));
            desk.pass("insights").await?;
            Ok(InsightResult {
                insights: found.iter().map(|i| js(i, "say")).collect(),
                matched_instinct_ids: found.iter().map(|i| string(i, "id").unwrap()).collect(),
            })
        })
    }

    fn record_outcome(
        &self,
        id: &str,
        success: bool,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        let desk = self.desk.clone();
        let id = id.to_owned();
        Some(Box::pin(async move {
            desk.note(object([
                ("outcome", text(id)),
                ("success", Value::Bool(success)),
            ]));
            desk.pass("record").await
        }))
    }
}

struct Manager {
    desk: Rc<Desk>,
    spec: Value,
    reply: Rc<RefCell<JsString>>,
}

impl Manager {
    fn made(&self, mode: &str, name: String) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        match string(&self.spec, mode).unwrap().as_str() {
            "throw" => Err(AppError::new("no such seat")),
            "none" => Ok(None),
            _ => Ok(Some(Rc::new(Llm {
                name,
                desk: self.desk.clone(),
                reply: self.reply.clone(),
            }))),
        }
    }

    fn listed(&self) -> Result<Vec<(String, String, String)>, AppError> {
        self.desk.note(text("available"));
        if string(&self.spec, "lists").as_deref() == Some("throw") {
            return Err(AppError::new("no seats"));
        }
        let entry = |e: &Value, key| string(e, key).unwrap();
        Ok(list(&self.spec, "entries")
            .iter()
            .map(|e| {
                (
                    entry(e, "name"),
                    entry(e, "label"),
                    entry(e, "defaultModel"),
                )
            })
            .collect())
    }
}

impl ProviderManagerRef for Manager {
    fn list_available(&self) -> Result<Vec<Seat>, AppError> {
        Ok(self
            .listed()?
            .into_iter()
            .map(|(name, label, default_model)| Seat {
                name,
                label,
                default_model,
                ..Seat::default()
            })
            .collect())
    }
}

impl PickedProviders for Manager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .listed()?
            .into_iter()
            .map(|(name, _, model)| AvailableProvider {
                name,
                default_model: Some(model),
            })
            .collect())
    }

    fn can_build_picked(&self) -> bool {
        given(&self.spec, "build")
    }

    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        assert!(order.is_none());
        self.desk.note(object([
            ("build", text(pick.seat.as_str())),
            ("model", text(pick.model.as_str())),
            (
                "baseline",
                text(format!("{}:{}", baseline.seat, baseline.model)),
            ),
            ("order", Value::Null),
        ]));
        self.made("build", format!("picked {}", pick.seat))
    }
}

impl MaterializingManager for Manager {
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.desk
            .note(object([("byName", text(name)), ("model", or_null(model))]));
        self.made("byName", format!("named {name}"))
    }
}

struct Chooser {
    desk: Rc<Desk>,
    spec: Value,
}

impl ModelChooser for Chooser {
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let baseline = &request.baseline;
        self.desk.note(object([
            ("choose", text(request.kind.as_str())),
            (
                "role",
                text(match request.role {
                    ChoiceRole::Worker => "worker",
                    ChoiceRole::Unmeasured => "unmeasured",
                }),
            ),
            (
                "baseline",
                text(format!("{}:{}", baseline.seat, baseline.model)),
            ),
        ]));
        let choose = member(&self.spec, "choose");
        match choose {
            Value::String(_) => Err(AppError::new("no records")),
            Value::Undefined => Ok(None),
            _ => Ok(Some(ModelPick {
                seat: string(choose, "seat").unwrap(),
                model: string(choose, "model").unwrap(),
                account_listed_model: true,
                why: "it is measured better".to_owned(),
                ..ModelPick::default()
            })),
        }
    }

    fn trial(&self, _: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Err(AppError::new("no trial is due"))
    }

    fn standing(
        &self,
        _: WorkloadType,
        _: ChoiceRole,
        _: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "unproven".to_owned(),
            n: 0.0,
            price: None,
        })
    }

    fn stands(&self, _: Option<&ModelPick>, _: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

fn selector(desk: &Rc<Desk>, spec: &Value) -> Rc<ModelSelector> {
    let chooser = Chooser {
        desk: desk.clone(),
        spec: spec.clone(),
    };
    let desk = desk.clone();
    Rc::new(ModelSelector::new(
        Rc::new(chooser),
        Box::new(move |decision| {
            desk.note(object([
                ("decision", text(decision.reason)),
                ("type", text(decision.task.r#type.as_str())),
            ]));
            Ok(())
        }),
        Rc::new(sb_rt::date_now),
    ))
}

fn taught(desk: &Rc<Desk>, dir: &TempDir, rows: &[Value]) -> InstinctRetriever {
    let storage = LearningStorage::with_strada_home(
        Db::spawn().unwrap(),
        dir.join("learning.db"),
        dir.join("home"),
    );
    storage.initialize().unwrap();
    let now = sb_rt::date_now();
    for row in rows {
        let id = string(row, "id").unwrap();
        let instinct = Instinct {
            name: id.as_str().into(),
            id,
            r#type: "error_fix".into(),
            status: string(row, "status")
                .unwrap_or_else(|| "active".to_owned())
                .as_str()
                .into(),
            confidence: 0.8,
            trigger_pattern: js(row, "triggerPattern"),
            action: js(row, "action"),
            context_conditions: Vec::new(),
            stats: InstinctStats {
                times_suggested: 10.0,
                times_applied: 8.0,
                times_failed: 2.0,
                success_rate: 0.8,
                average_execution_ms: 100.0,
                ..InstinctStats::default()
            },
            created_at: now,
            updated_at: now,
            evolved_to: None,
            source_trajectory_ids: Vec::new(),
            tags: Vec::new(),
            embedding: None,
            bayesian_alpha: None,
            bayesian_beta: None,
            cooling_started_at: None,
            cooling_failures: None,
            origin_session_id: None,
            origin_boot_count: None,
            cross_session_hit_count: None,
            migrated_at: None,
            factor_recency: None,
            factor_consistency: None,
            factor_scope_breadth: None,
            factor_user_validation: None,
            factor_cross_session: None,
            trust_level: None,
            seed: None,
            scope_type: None,
            user_id: None,
        };
        storage.create_instinct(&instinct, None).unwrap();
    }
    storage.flush().unwrap();
    let desk = desk.clone();
    InstinctRetriever::new(
        PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
        InstinctRetrieverOptions {
            storage: Some(storage),
            on_outcome: Some(Rc::new(move |id, success| {
                desk.note(object([
                    ("credited", text(id)),
                    ("success", Value::Bool(success)),
                ]));
                Ok(())
            })),
            ..InstinctRetrieverOptions::default()
        },
    )
}

async fn run(world: Value, log: String) -> Value {
    sb_rt::use_virtual_time();
    set_clock(num(&world, "start").unwrap());
    let read = std::fs::metadata(&log).map_or(0, |m| m.len() as usize);
    let desk = Rc::new(Desk {
        order: RefCell::default(),
        log,
        read: Cell::new(read),
        holding: RefCell::default(),
        failing: RefCell::default(),
        held: RefCell::default(),
    });
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let uninstall = given(&world, "chooser")
        .then(|| install_model_selector(selector(&desk, member(&world, "chooser"))));

    let queue = Rc::new(Queue(RefCell::default()));
    let engine = Rc::new(ObservationEngine::new());
    engine.register(queue.clone());
    let stdout = Rc::new(RefCell::new(JsString::default()));
    if flag(&world, "git") {
        let (desk, stdout) = (desk.clone(), stdout.clone());
        engine.register(Rc::new(GitStateObserver::new(
            "/work/game",
            Some(0.0),
            Some(Rc::new(move |_, _| {
                let (desk, stdout) = (desk.clone(), stdout.clone());
                let run = start(async move {
                    desk.note(text("git"));
                    desk.pass("git").await?;
                    let stdout = stdout.borrow().clone();
                    Ok::<_, AppError>(stdout)
                });
                Box::pin(async move {
                    Ok(GitRun {
                        exit_code: 0,
                        stdout: run.await?,
                    })
                })
            })),
        )));
    }

    let reply = Rc::new(RefCell::new(JsString::default()));
    let tasks = Rc::new(Tasks {
        desk: desk.clone(),
        known: RefCell::default(),
        foreground: Cell::new(0.0),
    });
    let dir = TempDir::new().unwrap();
    let retriever: Option<Rc<dyn InstinctRetrieverRef>> = if given(&world, "taught") {
        Some(Rc::new(taught(&desk, &dir, list(&world, "taught"))))
    } else if given(&world, "insights") {
        Some(Rc::new(Retriever {
            desk: desk.clone(),
            insights: list(&world, "insights").to_vec(),
        }))
    } else {
        None
    };
    let manager = given(&world, "manager").then(|| {
        Rc::new(Manager {
            desk: desk.clone(),
            spec: member(&world, "manager").clone(),
            reply: reply.clone(),
        })
    });
    let router = manager.clone().map(|manager| {
        Rc::new(ProviderRouter::new(
            manager,
            RoutingPreset::Balanced,
            ProviderRouterOptions {
                provider_health: Some(Rc::new(health.clone())),
                ..ProviderRouterOptions::default()
            },
        ))
    });
    let core = AgentCore::new(AgentCoreParts {
        observation_engine: engine,
        priority_scorer: PriorityScorer::new(retriever.clone()),
        provider: Rc::new(Llm {
            name: "default".to_owned(),
            desk: desk.clone(),
            reply: reply.clone(),
        }),
        task_manager: tasks.clone(),
        channel: Rc::new(Chat(desk.clone())),
        budget_tracker: Rc::new(Budget(desk.clone())),
        instinct_retriever: retriever,
        config: PartialAgentCoreConfig {
            min_reasoning_interval_ms: Some(0.0),
            ..PartialAgentCoreConfig::default()
        },
        provider_router: router.filter(|_| !flag(&world, "noRouter")),
        provider_manager: manager
            .filter(|_| !flag(&world, "noManager"))
            .map(|m| m as Rc<dyn MaterializingManager>),
        health: health.clone(),
    });
    let tick = |after: f64, done: String| {
        let (core, desk) = (core.clone(), desk.clone());
        start(async move {
            for _ in 0..after as usize {
                sb_rt::yield_now().await;
            }
            start(core.tick()).await;
            desk.note(text(done));
        });
    };

    let notifier = Rc::new(AgentNotifier::new(
        Rc::new(Chat(desk.clone())),
        "ops",
        AgentNotifierConfig {
            mode: Some(NotifierMode::Standard),
            min_chat_level: None,
            min_notification_interval_ms: Some(0.0),
        },
    ));

    let mut out = Vec::new();
    for step in list(&world, "steps") {
        desk.hear_log();
        desk.order.borrow_mut().clear();
        match string(step, "op").unwrap().as_str() {
            "at" => set_clock(num(step, "t").unwrap()),
            "push" => queue.0.borrow_mut().extend_from_slice(list(step, "obs")),
            "reply" => *reply.borrow_mut() = js(step, "text"),
            "hold" => *desk.holding.borrow_mut() = names(step),
            "fail" => *desk.failing.borrow_mut() = names(step),
            "fg" => tasks.foreground.set(num(step, "value").unwrap()),
            "stdout" => *stdout.borrow_mut() = js(step, "text"),
            "task" => {
                let status = match string(step, "status").unwrap().as_str() {
                    "completed" => TaskStatus::Completed,
                    "failed" => TaskStatus::Failed,
                    "blocked" => TaskStatus::Blocked,
                    "cancelled" => TaskStatus::Cancelled,
                    "executing" => TaskStatus::Executing,
                    other => panic!("no status {other}"),
                };
                let id = string(step, "id").unwrap();
                if let Some(task) = tasks.known.borrow_mut().iter_mut().find(|t| t.id == id) {
                    task.status = status;
                }
            }
            "activity" => core.on_user_activity(string(step, "chat").as_deref()),
            "cooling" => {
                for _ in 0..10 {
                    health.record_failure(&string(step, "name").unwrap(), "quota");
                }
            }
            "ticks" => {
                for i in 0..num(step, "n").unwrap() as usize {
                    tick(0.0, format!("tick {i} done"));
                }
                desk.note(text("called"));
                start(beside(desk.clone()));
            }
            "notify" => {
                let options = AgentNotificationOptions::default();
                let said = js(step, "text");
                let (told, heard, noted) = (notifier.clone(), desk.clone(), said.clone());
                start(async move {
                    let call =
                        async move { told.notify_action(&noted, &"why".into(), options).await };
                    start(call).await;
                    heard.note(text("action done"));
                });
                let (told, heard) = (notifier.clone(), desk.clone());
                start(async move {
                    start(async move { told.notify_observation(&said, options).await }).await;
                    heard.note(text("observation done"));
                });
                desk.note(text("called"));
                start(beside(desk.clone()));
            }
            "release" => {
                let open = desk
                    .held
                    .borrow_mut()
                    .remove(&string(step, "name").unwrap());
                for go in open.unwrap_or_default() {
                    go.settle(());
                }
                if flag(step, "tick") {
                    tick(
                        num(step, "after").unwrap_or(0.0),
                        "late tick done".to_owned(),
                    );
                }
                start(beside(desk.clone()));
            }
            other => panic!("no step {other}"),
        }
        for _ in 0..5 {
            flush().await;
        }
        desk.hear_log();
        let mut order = desk.order.borrow_mut();
        while matches!(order.last(), Some(Value::Number(_))) {
            order.pop();
        }
        out.push(mask(&Value::Array(std::mem::take(&mut *order))));
    }
    if let Some(uninstall) = uninstall {
        uninstall();
    }
    Value::Array(out)
}

#[test]
fn a_tick_does_things_in_the_order_of_the_original() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink())).unwrap();
    let fixture = std::env::var("SB_AGENT_CORE_ORDER").map_or_else(
        |_| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-daemon/W9-DMN3/order.json")
        },
        std::path::PathBuf::from,
    );
    sb_replay::assert_replay(&fixture, |case: &Case| {
        let (world, log) = (case.input.clone(), file.clone());
        Outcome::ok(sb_rt::run(async move { run(world, log).await }).unwrap())
    });
}
