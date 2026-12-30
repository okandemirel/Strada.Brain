//! The recorded scripts of the original `agent-core`, replayed step by step: the same prompts on
//! the provider's wire, the same log lines, submissions and messages.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use agent_core_support::world::{flush, set_clock};
use agent_core_support::{Budget, Chat, Tasks};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFiredEvent};
use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::agent_core::agent_core::{AgentCore, AgentCoreParts, workspace_policy_for};
use sb_daemon::agent_core::agent_core_types::{
    ActionDecision, InstinctRetrieverRef, PartialAgentCoreConfig,
};
use sb_daemon::agent_core::agent_notifier::{
    AgentNotificationOptions, AgentNotificationUrgency, AgentNotifier, AgentNotifierConfig,
    NotifierMode,
};
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observation_types::{AgentObservation, ObservationSource, Observer};
use sb_daemon::agent_core::observers::file_watch_observer::FileEventType;
use sb_daemon::agent_core::observers::git_state_observer::{
    GitRun, describe_git_status, should_report_git_growth, summarize_git_status,
};
use sb_daemon::agent_core::observers::index::{
    BuildStateObserver, FileEvent, FileWatchObserver, GitStateObserver, TestResult,
    TestResultObserver, TriggerObserver, UserActivityObserver,
};
use sb_daemon::agent_core::observers::trigger_observer::{FiredMetadata, TriggerRegistryRef};
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_daemon::agent_core::reasoning_prompt::{
    ReasoningPromptParams, build_reasoning_prompt, parse_reasoning_response,
};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, parse_js, stringify};
use sb_learning::agents::instinct_retriever::InsightResult;
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::{OpenAiProvider, OpenAiProviderAuth, ProviderDeps};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry, SuccessKind,
};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::{Case, Outcome, TempDir, number, object, to_number};
use sb_rt::{Bus, Task};
use sb_security::security::browser_security::FetchBody;
use sb_verify::agents::autonomy::self_verification::GlobalBuildState;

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
    match member(value, key) {
        Value::Undefined | Value::Null => None,
        v => Some(to_number(v)),
    }
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    member(value, key).as_bool()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    member(value, key).as_array().unwrap_or_default()
}

fn strings(items: impl IntoIterator<Item = JsString>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

fn text(s: impl Into<JsString>) -> Value {
    Value::String(s.into())
}

fn source(name: &str) -> ObservationSource {
    use ObservationSource as S;
    [
        S::FileWatch,
        S::Git,
        S::Test,
        S::Build,
        S::User,
        S::Trigger,
        S::Schedule,
        S::TaskOutcome,
    ]
    .into_iter()
    .find(|s| s.as_str() == name)
    .unwrap_or_else(|| panic!("no source {name}"))
}

/// An observation as the script made it up.
fn observation(value: &Value) -> AgentObservation {
    AgentObservation {
        id: string(value, "id").unwrap(),
        source: source(&string(value, "source").unwrap()),
        priority: num(value, "priority").unwrap(),
        summary: js(value, "summary"),
        context: Object::new(),
        timestamp: sb_rt::date_now(),
        actionable: flag(value, "actionable").unwrap_or(true),
    }
}

/// What a step left behind.
#[derive(Default)]
struct Trace {
    requests: RefCell<Vec<Value>>,
    asked: RefCell<Vec<Value>>,
    outcomes: RefCell<Vec<Value>>,
    git_runs: RefCell<Vec<Value>>,
}

fn take(list: &RefCell<Vec<Value>>) -> Value {
    Value::Array(list.borrow_mut().drain(..).collect())
}

// ── The provider's wire ────────────────────────────────────────────────────

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let done = Task::pending();
        done.settle(Ok(self.0.borrow_mut().take()));
        done
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
}

/// The script's `{id:WORDS}`: the id of the observation line that holds WORDS.
fn with_ids(reply: &str, prompt: &str) -> String {
    let mut out = String::new();
    let mut rest = reply;
    while let Some((before, after)) = rest.split_once("{id:") {
        let (words, tail) = after.split_once('}').unwrap();
        let id = prompt
            .lines()
            .filter(|line| line.contains(words) && line.starts_with("- ["))
            .find_map(|line| line.split_once("] (id: ")?.1.split_once(", priority: "))
            .map_or("nobody", |(id, _)| id);
        out.push_str(before);
        out.push_str(id);
        rest = tail;
    }
    out + rest
}

struct Wire {
    trace: Rc<Trace>,
    reply: RefCell<Value>,
}

impl Fetch for Wire {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        assert!(url.ends_with("/v1/chat/completions"), "{url}");
        let sent = match init.body {
            Some(FetchBody::Text(body)) => parse(&body).unwrap(),
            _ => panic!("no body"),
        };
        let messages = member(&sent, "messages").clone();
        let prompt = js(messages.as_array().unwrap().last().unwrap(), "content").to_string_lossy();
        self.trace.requests.borrow_mut().push(messages);
        let reply = self.reply.borrow().clone();
        let (status, body) = match num(&reply, "status") {
            Some(status) => (
                status,
                object([(
                    "error",
                    object([("message", member(&reply, "text").clone())]),
                )]),
            ),
            None => {
                let content = match member(&reply, "text").as_str() {
                    Some(t) => match t.to_utf8() {
                        Some(t) => text(with_ids(&t, &prompt)),
                        None => Value::String(t.clone()),
                    },
                    None => text(""),
                };
                let message = object([("role", text("assistant")), ("content", content)]);
                let choice = object([
                    ("index", number(0.0)),
                    ("finish_reason", text("stop")),
                    ("message", message),
                ]);
                let usage = object([
                    ("prompt_tokens", number(100.0)),
                    ("completion_tokens", number(10.0)),
                    ("total_tokens", number(110.0)),
                ]);
                (
                    200.0,
                    object([
                        ("id", text("c1")),
                        ("object", text("chat.completion")),
                        ("model", text("gpt-x")),
                        ("choices", Value::Array(vec![choice])),
                        ("usage", usage),
                    ]),
                )
            }
        };
        let mut headers = Headers::new();
        headers.push("content-type", "application/json");
        let body = stringify(&body).unwrap().into_bytes();
        let done = Task::pending();
        done.settle(Ok(Response::new(
            status,
            headers,
            Some(Rc::new(Once(RefCell::new(Some(body))))),
        )));
        done
    }
}

struct NoCodex;

impl SpawnSync for NoCodex {
    fn spawn_sync(&self, _: &str, _: &[&str], _: SyncOptions) -> Result<SyncResult, AppError> {
        panic!("an API key client starts no program")
    }
}

fn provider(wire: Rc<Wire>) -> Rc<dyn IAIProvider> {
    let deps = ProviderDeps {
        http: wire,
        env: Env::default(),
        spawn_sync: Rc::new(NoCodex),
    };
    Rc::new(
        OpenAiProvider::new(
            OpenAiProviderAuth::from("k"),
            "gpt-x",
            "http://127.0.0.1:9/v1",
            "OpenAI",
            deps,
        )
        .unwrap(),
    )
}

// ── The other doubles ──────────────────────────────────────────────────────

struct Queue {
    items: RefCell<Vec<Value>>,
    throws: Cell<bool>,
}

impl Observer for Queue {
    fn name(&self) -> &str {
        "queue"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        if self.throws.get() {
            return Err(AppError::new("observer down"));
        }
        Ok(self
            .items
            .borrow_mut()
            .drain(..)
            .map(|v| observation(&v))
            .collect())
    }
}

struct Registry(Value);

impl TriggerRegistryRef for Registry {
    fn metadata_of(&self, name: &str) -> Option<FiredMetadata> {
        let entry = self.0.get(name)?;
        Some(FiredMetadata {
            r#type: entry.get("type").and_then(Value::as_str).cloned(),
            description: entry.get("description").and_then(Value::as_str).cloned(),
        })
    }
}

struct Retriever {
    insights: Vec<Value>,
    outcomes: bool,
    insights_fail: Cell<bool>,
    record_fails: Cell<bool>,
    trace: Rc<Trace>,
}

impl InstinctRetrieverRef for Retriever {
    fn get_insights_for_task(
        &self,
        description: JsString,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        self.trace
            .asked
            .borrow_mut()
            .push(Value::String(description.clone()));
        let result = if self.insights_fail.get() {
            Err(AppError::new("retriever down"))
        } else {
            let whole = description.to_string_lossy();
            let found = || {
                self.insights
                    .iter()
                    .filter(|i| whole.contains(&string(i, "when").unwrap()))
            };
            Ok(InsightResult {
                insights: found().map(|i| js(i, "say")).collect(),
                matched_instinct_ids: found().map(|i| string(i, "id").unwrap()).collect(),
            })
        };
        Box::pin(std::future::ready(result))
    }

    fn record_outcome(
        &self,
        id: &str,
        success: bool,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        if !self.outcomes {
            return None;
        }
        self.trace.outcomes.borrow_mut().push(object([
            ("id", text(id)),
            ("success", Value::Bool(success)),
        ]));
        let result = if self.record_fails.get() {
            Err(AppError::new("store full"))
        } else {
            Ok(())
        };
        Some(Box::pin(std::future::ready(result)))
    }
}

// ── A world ────────────────────────────────────────────────────────────────

/// The lines logged since `from` that are this unit's.
fn logged(file: &str, from: &mut usize) -> Value {
    let all = std::fs::read(file).unwrap_or_default();
    let new = String::from_utf8(all.get(*from..).unwrap_or_default().to_vec()).unwrap();
    *from = all.len();
    let lines = new.lines().filter_map(|line| {
        let parsed = parse_js(&line.into()).unwrap();
        let mut entry = parsed.as_object().unwrap().clone();
        entry.remove("timestamp");
        entry.remove("service");
        let message = entry
            .get("message")
            .and_then(Value::as_str)?
            .to_string_lossy();
        ["AgentCore", "AgentNotifier", "Instinct"]
            .iter()
            .any(|p| message.starts_with(p))
            .then_some(Value::Object(entry))
    });
    Value::Array(lines.collect())
}

/// Every UUID in every string is `<id>`.
fn mask(value: &Value) -> Value {
    fn units(s: &JsString) -> JsString {
        let s16 = s.units();
        let hex = |u: u16| {
            u8::try_from(u).is_ok_and(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        let uuid = |at: usize| {
            s16.get(at..at + 36).is_some_and(|w| {
                w.iter().enumerate().all(|(i, &u)| match i {
                    8 | 13 | 18 | 23 => u == u16::from(b'-'),
                    14 => u == u16::from(b'4'),
                    _ => hex(u),
                })
            })
        };
        let mut out = Vec::new();
        let mut at = 0;
        while at < s16.len() {
            if uuid(at) {
                out.extend("<id>".encode_utf16());
                at += 36;
            } else {
                out.push(s16[at]);
                at += 1;
            }
        }
        JsString::from_units(out)
    }
    match value {
        Value::String(s) => Value::String(units(s)),
        Value::Array(items) => Value::Array(items.iter().map(mask).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), mask(v))).collect()),
        other => other.clone(),
    }
}

fn urgency(name: &str) -> AgentNotificationUrgency {
    match name {
        "low" => AgentNotificationUrgency::Low,
        "medium" => AgentNotificationUrgency::Medium,
        "high" => AgentNotificationUrgency::High,
        "critical" => AgentNotificationUrgency::Critical,
        other => panic!("no urgency {other}"),
    }
}

fn status(name: &str) -> TaskStatus {
    match name {
        "completed" => TaskStatus::Completed,
        "failed" => TaskStatus::Failed,
        "blocked" => TaskStatus::Blocked,
        "cancelled" => TaskStatus::Cancelled,
        "executing" => TaskStatus::Executing,
        other => panic!("no status {other}"),
    }
}

async fn run(world: Value, log: Rc<(String, Cell<usize>)>) -> Value {
    sb_rt::use_virtual_time();
    set_clock(num(&world, "start").unwrap());
    let trace = Rc::new(Trace::default());
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());

    let queue = Rc::new(Queue {
        items: RefCell::default(),
        throws: Cell::new(false),
    });
    let build = Rc::new(RefCell::new(GlobalBuildState::default()));
    let owned = Rc::new(Cell::new(false));
    let git = Rc::new(RefCell::new(object([
        ("stdout", text("")),
        ("exitCode", number(0.0)),
    ])));
    let events = Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
    let mut files = None;
    let mut tests = None;

    let engine = Rc::new(ObservationEngine::new());
    for kind in list(&world, "observers") {
        let observer: Rc<dyn Observer> = match kind.as_str().unwrap().to_string_lossy().as_str() {
            "queue" => queue.clone(),
            "build" => {
                let (build, owned) = (build.clone(), owned.clone());
                Rc::new(BuildStateObserver::with_owner(
                    Rc::new(move || build.borrow().clone()),
                    Rc::new(move || owned.get()),
                ))
            }
            "git" => {
                let (git, trace) = (git.clone(), trace.clone());
                Rc::new(GitStateObserver::new(
                    string(&world, "project").unwrap_or_else(|| "/work/game".to_owned()),
                    num(&world, "gitInterval"),
                    Some(Rc::new(move |args: Vec<String>, timeout_ms| {
                        trace.git_runs.borrow_mut().push(object([
                            ("args", strings(args.into_iter().map(JsString::from))),
                            ("timeoutMs", number(timeout_ms)),
                        ]));
                        let git = git.borrow();
                        let result = if flag(&git, "fails") == Some(true) {
                            Err(AppError::new("git is gone"))
                        } else {
                            Ok(GitRun {
                                exit_code: num(&git, "exitCode").unwrap() as i32,
                                stdout: js(&git, "stdout"),
                            })
                        };
                        Box::pin(std::future::ready(result))
                    })),
                ))
            }
            "trigger" => Rc::new(TriggerObserver::new(
                Rc::new(Registry(member(&world, "registry").clone())),
                events.clone(),
            )),
            "user" => Rc::new(UserActivityObserver::new(num(&world, "idleMs"))),
            "file" => {
                let observer = Rc::new(FileWatchObserver::new());
                files = Some(observer.clone());
                observer
            }
            "test" => {
                let observer = Rc::new(TestResultObserver::new());
                tests = Some(observer.clone());
                observer
            }
            other => panic!("no observer {other}"),
        };
        engine.register(observer);
    }

    let tasks = Rc::new(Tasks::default());
    tasks
        .counts_nothing
        .set(flag(&world, "countsForeground") == Some(false));
    let chat = Rc::new(Chat::default());
    let budget = Rc::new(Budget::default());
    let retriever = member(&world, "retriever").as_str().map(|mode| {
        Rc::new(Retriever {
            insights: list(&world, "insights").to_vec(),
            outcomes: mode.to_string_lossy() == "outcomes",
            insights_fail: Cell::new(false),
            record_fails: Cell::new(false),
            trace: trace.clone(),
        })
    });
    let wire = Rc::new(Wire {
        trace: trace.clone(),
        reply: RefCell::new(object([("text", text(""))])),
    });
    let insightful = retriever.clone().map(|r| r as Rc<dyn InstinctRetrieverRef>);
    let config = member(&world, "config");
    let core = AgentCore::new(AgentCoreParts {
        observation_engine: engine.clone(),
        priority_scorer: PriorityScorer::new(insightful.clone()),
        provider: provider(wire.clone()),
        task_manager: tasks.clone(),
        channel: chat.clone(),
        budget_tracker: budget.clone(),
        instinct_retriever: insightful,
        config: PartialAgentCoreConfig {
            min_observation_priority: num(config, "minObservationPriority"),
            min_reasoning_interval_ms: num(config, "minReasoningIntervalMs"),
            budget_floor_pct: num(config, "budgetFloorPct"),
        },
        provider_router: None,
        provider_manager: None,
        health: health.clone(),
    });
    let given = member(&world, "notifier");
    let notifier = AgentNotifier::new(
        chat.clone(),
        "ops",
        AgentNotifierConfig {
            mode: string(given, "mode").map(|m| {
                assert_eq!(m, "standard");
                NotifierMode::Standard
            }),
            min_chat_level: string(given, "minChatLevel").map(|n| urgency(&n)),
            min_notification_interval_ms: num(given, "minNotificationIntervalMs"),
        },
    );
    // What was logged before this world.
    logged(&log.0, &mut log.1.get().clone());
    let mut from = std::fs::metadata(&log.0).map_or(0, |m| m.len() as usize);

    let mut out = Vec::new();
    for step in list(&world, "steps") {
        match string(step, "op").unwrap().as_str() {
            "at" => set_clock(num(step, "t").unwrap()),
            op @ ("tick" | "two") => {
                if !matches!(member(step, "reply"), Value::Undefined) {
                    *wire.reply.borrow_mut() = member(step, "reply").clone();
                }
                if op == "two" {
                    let first = sb_rt::start(core.tick());
                    let second = sb_rt::start(core.tick());
                    first.await;
                    second.await;
                } else {
                    sb_rt::start(core.tick()).await;
                }
            }
            "push" => queue
                .items
                .borrow_mut()
                .extend_from_slice(list(step, "obs")),
            "inject" => engine.inject(observation(member(step, "obs"))),
            "queueThrows" => queue.throws.set(flag(step, "value").unwrap()),
            "build" => {
                let state = member(step, "state");
                *build.borrow_mut() = GlobalBuildState {
                    pending_files: list(state, "pending")
                        .iter()
                        .map(|f| f.as_str().unwrap().to_string_lossy())
                        .collect(),
                    has_compilable_changes: flag(state, "compilable").unwrap(),
                    last_build_ok: flag(state, "ok"),
                };
                owned.set(flag(step, "owned").unwrap_or(false));
            }
            "git" => *git.borrow_mut() = member(step, "result").clone(),
            "fire" => events.emit(&DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
                trigger_name: string(step, "name").unwrap(),
                task_id: string(step, "taskId"),
                timestamp: sb_rt::date_now(),
            })),
            "file" => files.as_ref().unwrap().push_event(FileEvent {
                r#type: match string(step, "type").unwrap().as_str() {
                    "add" => FileEventType::Add,
                    "change" => FileEventType::Change,
                    _ => FileEventType::Unlink,
                },
                path: string(step, "path").unwrap(),
                timestamp: sb_rt::date_now(),
            }),
            "tests" => {
                let result = member(step, "result");
                tests.as_ref().unwrap().push_result(TestResult {
                    passed: num(result, "passed").unwrap(),
                    failed: num(result, "failed").unwrap(),
                    skipped: num(result, "skipped").unwrap(),
                    duration: 1.0,
                    timestamp: sb_rt::date_now(),
                    failed_tests: member(result, "failedTests")
                        .as_array()
                        .map(|tests| tests.iter().map(|t| t.as_str().unwrap().clone()).collect()),
                });
            }
            "activity" => core.on_user_activity(string(step, "chat").as_deref()),
            "fg" => tasks.foreground.set(num(step, "value").unwrap()),
            "mode" => {
                let Value::Object(set) = member(step, "set") else {
                    panic!("no modes")
                };
                for (key, value) in set.iter() {
                    let on = value
                        .as_str()
                        .is_some_and(|v| v.to_string_lossy() == "throw");
                    match key.to_string_lossy().as_str() {
                        "submit" => tasks.submit_fails.set(on),
                        "list" => tasks.list_fails.set(on),
                        "count" => tasks.count_fails.set(on),
                        "status" => tasks.status_fails.set(on),
                        "send" => chat.fails.set(on),
                        "budget" => budget.fails.set(on),
                        "insights" => retriever.as_ref().unwrap().insights_fail.set(on),
                        "record" => retriever.as_ref().unwrap().record_fails.set(on),
                        other => panic!("no mode {other}"),
                    }
                }
            }
            "pct" => budget.pct.set(num(step, "value").unwrap()),
            "task" => tasks.set_status(
                &string(step, "id").unwrap(),
                status(&string(step, "status").unwrap()),
            ),
            "providers" => {
                for _ in 0..10 {
                    if flag(step, "down") == Some(true) {
                        health.record_failure("alpha", "quota");
                    } else {
                        health.record_success("alpha", SuccessKind::Real);
                    }
                }
            }
            "notify" => {
                let options = member(step, "options");
                let options = AgentNotificationOptions {
                    urgency: string(options, "urgency").map(|n| urgency(&n)),
                    hard_blocker: flag(options, "hardBlocker"),
                    final_completion: flag(options, "finalCompletion"),
                };
                let said = js(step, "text");
                if string(step, "kind").unwrap() == "action" {
                    notifier.notify_action(&said, &"why".into(), options).await;
                } else {
                    notifier.notify_observation(&said, options).await;
                }
            }
            "stop" => core.stop(),
            other => panic!("no step {other}"),
        }
        flush().await;
        flush().await;

        let held: Vec<_> = tasks.submits.borrow_mut().drain(..).collect();
        let submits = held
            .into_iter()
            .map(|(chat_id, channel_type, prompt, origin, policy)| {
                let mut entry = Object::new();
                entry.insert("chatId", text(chat_id));
                entry.insert("channelType", text(channel_type));
                entry.insert("prompt", text(prompt));
                entry.insert("origin", origin.map_or(Value::Undefined, text));
                if let Some(policy) = policy {
                    entry.insert("workspacePolicy", text(policy));
                }
                Value::Object(entry)
            });
        let sends = chat
            .sends
            .borrow_mut()
            .drain(..)
            .map(|(chat_id, said)| object([("chatId", text(chat_id)), ("text", text(said))]))
            .collect();
        let lists = strings(tasks.lists.borrow_mut().drain(..).map(JsString::from));
        let counts = tasks
            .counts
            .borrow_mut()
            .drain(..)
            .map(|c| strings(c.into_iter().map(JsString::from)))
            .collect();
        out.push(mask(&object([
            ("logs", logged(&log.0, &mut from)),
            ("requests", take(&trace.requests)),
            ("submits", Value::Array(submits.collect())),
            ("sends", Value::Array(sends)),
            ("lists", lists),
            ("counts", Value::Array(counts)),
            ("asked", take(&trace.asked)),
            ("outcomes", take(&trace.outcomes)),
            ("gitRuns", take(&trace.git_runs)),
        ])));
    }
    log.1.set(from);
    object([("steps", Value::Array(out))])
}

// ── The pure functions ─────────────────────────────────────────────────────

/// `JSON.parse(JSON.stringify(decision))`.
fn decision(d: &ActionDecision) -> Value {
    let mut out = Object::new();
    out.insert("action", text(d.action.as_str()));
    for (key, value) in [
        ("goal", &d.goal),
        ("message", &d.message),
        ("question", &d.question),
    ] {
        if let Some(value) = value {
            out.insert(key, Value::String(value.clone()));
        }
    }
    out.insert("reasoning", Value::String(d.reasoning.clone()));
    if let Some(ids) = &d.batch_observation_ids {
        out.insert("batchObservationIds", strings(ids.iter().cloned()));
    }
    if let Some(n) = d.defer_minutes {
        out.insert("deferMinutes", number(n));
    }
    if let Some(adjustments) = &d.adjustments {
        out.insert("adjustments", adjustments.to_value());
    }
    if d.unparsed {
        out.insert("unparsed", Value::Bool(true));
    }
    parse_js(&stringify(&Value::Object(out)).unwrap().into()).unwrap()
}

fn pure(case: &Case) -> Value {
    let input = &case.input;
    match case.op.as_str() {
        "parse" => decision(&parse_reasoning_response(member(input, "text").as_str())),
        "git" => {
            let lines: Vec<JsString> = list(input, "lines")
                .iter()
                .map(|l| l.as_str().unwrap().clone())
                .collect();
            let b = summarize_git_status(&lines).unwrap();
            let s = &b.by_status;
            let by_status = object([
                ("modified", number(s.modified)),
                ("untracked", number(s.untracked)),
                ("deleted", number(s.deleted)),
                ("added", number(s.added)),
                ("renamed", number(s.renamed)),
            ]);
            let top = b
                .top_dirs
                .iter()
                .map(|(d, n)| Value::Array(vec![Value::String(d.clone()), number(*n)]))
                .collect();
            let breakdown = object([
                ("total", number(b.total)),
                ("own", number(b.own)),
                ("systemOutput", number(b.system_output)),
                ("byStatus", by_status),
                ("topDirs", Value::Array(top)),
                ("sample", strings(b.sample.iter().cloned())),
            ]);
            let said = describe_git_status(&b, num(input, "since").unwrap());
            object([("breakdown", breakdown), ("text", Value::String(said))])
        }
        "growth" => Value::Bool(should_report_git_growth(
            num(input, "own").unwrap(),
            num(input, "last").unwrap(),
        )),
        "policy" => {
            let found = workspace_policy_for(
                [source(&string(input, "source").unwrap())],
                &js(input, "goal"),
            );
            text(found.unwrap_or("lease"))
        }
        "prompt" => {
            let many = |key| list(input, key).iter().map(observation).collect::<Vec<_>>();
            let insights: Vec<JsString> = list(input, "learnedInsights")
                .iter()
                .map(|l| l.as_str().unwrap().clone())
                .collect();
            Value::String(build_reasoning_prompt(&ReasoningPromptParams {
                observations: &many("observations"),
                budget_remaining_pct: num(input, "budgetRemainingPct").unwrap(),
                active_task_count: num(input, "activeTaskCount").unwrap(),
                active_foreground_task_count: num(input, "activeForegroundTaskCount").unwrap(),
                learned_insights: &insights,
                recent_history: &many("recentHistory"),
            }))
        }
        other => panic!("no op {other}"),
    }
}

#[test]
fn scripted_ticks_give_the_decisions_of_the_original() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink())).unwrap();
    let log = Rc::new((file, Cell::new(0)));
    let fixture = std::env::var("SB_AGENT_CORE_CASES").map_or_else(
        |_| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-daemon/W9-DMN3/cases.json")
        },
        std::path::PathBuf::from,
    );
    sb_replay::assert_replay(&fixture, |case: &Case| {
        let world = case.input.clone();
        let log = Rc::clone(&log);
        Outcome::ok(match case.op.as_str() {
            "world" => sb_rt::run(async move { run(world, log).await }).unwrap(),
            _ => pure(case),
        })
    });
}
