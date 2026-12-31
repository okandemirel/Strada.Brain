//! Resume trees, goal trees and locks around eviction and cleanup, collaborators that throw,
//! folders that cannot be written, retrieval with entries and a timeout, and how many microtasks
//! each async call takes, against what the original did (`fixtures/sb-session/W6-SESS/life.ts`).
//! `SB_LIFE_FIXTURE` replays another recording.

mod mock_memory;
mod support;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use mock_memory::Memory;
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::core::event_bus::{LearningEvent, ReRetrievalReason};
use sb_contracts::goals::types::{GoalNodes, GoalTree};
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_js::{JsString, Regex};
use sb_learning::agents::instinct_retriever::InsightResult;
use sb_replay::{Case, Outcome, TempDir, load_here};
use sb_rt::{Emit, Task, date_now, start};
use sb_session::SessionError;
use sb_session::agents::memory_refresher::{
    InsightSource, MemoryRefresher, MemoryRefresherDeps, RefreshReason, RefreshResult,
};
use sb_session::agents::orchestrator_session_manager::{
    FinalResponse, InteractionPolicy, SessionManager, SessionManagerDeps, SessionSummarizer,
    TaskExecutionStore,
};
use sb_verify::agents::autonomy::execution_journal::{ExecutionJournal, ExecutionJournalSnapshot};
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};
use support::journal::Journal;
use support::{messages, object};

fn s(text: &str) -> Value {
    Value::from(text)
}

fn n(value: f64) -> Value {
    Value::Number(value)
}

fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn or_null(value: Option<Value>) -> Value {
    value.unwrap_or(Value::Null)
}

fn js(value: &JsString) -> Value {
    Value::String(value.clone())
}

fn item(value: &Value, at: usize) -> Value {
    or_null(value.as_array().and_then(|a| a.get(at).cloned()))
}

fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_default()
}

fn text(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn string(value: &Value) -> String {
    text(value).to_string_lossy()
}

fn optional(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(JsString::to_string_lossy)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

fn number(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_number).unwrap_or(0.0)
}

/// `[name, message]` as an error.
fn failure(value: &Value) -> AppError {
    let mut error = AppError::new(string(&item(value, 1)));
    error.name = string(&item(value, 0));
    error
}

/// How many awaits of a settled task pass before `task` has run a reaction.
async fn ticks<T: Clone + 'static>(task: &Task<T>) -> f64 {
    let done = Rc::new(Cell::new(false));
    let mark = done.clone();
    task.react(move |_| mark.set(true));
    let mut count = 0.0;
    while !done.get() && count < 100.0 {
        start(async {}).await;
        count += 1.0;
    }
    count
}

struct World {
    journal: Rc<Journal>,
    pill: bool,
    fail: RefCell<Option<String>>,
    stored: RefCell<Value>,
    gate: RefCell<Option<InteractionGateState>>,
}

impl World {
    fn asked(&self, items: Vec<Value>) -> Result<(), AppError> {
        self.journal.push(items);
        match &*self.fail.borrow() {
            Some(message) => Err(AppError::new(message.as_str())),
            None => Ok(()),
        }
    }
}

struct Channel(Rc<World>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0.asked(vec![s("sendText"), s(chat_id), js(text)])
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let ids = options.and_then(|o| o.response_attribution).map(|a| {
            let ids = a.instinct_ids.iter().map(|id| s(id));
            list(ids.collect())
        });
        self.0.asked(vec![
            s("sendMarkdown"),
            s(chat_id),
            js(markdown),
            or_null(ids),
        ])
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        self.0.pill.then(|| {
            let sent = self
                .0
                .asked(vec![s("sendSystemMessage"), s(chat_id), js(text)]);
            Box::pin(std::future::ready(sent)) as LocalFuture<'a, _>
        })
    }
}

impl InteractionPolicy for World {
    fn get(&self, _: &str) -> Option<InteractionGateState> {
        self.gate.borrow().clone()
    }
}

impl SessionSummarizer for World {
    fn summarize_and_update_profile(
        &self,
        chat_id: String,
        messages: Vec<ConversationMessage>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let answer = self.asked(vec![s("summarize"), s(&chat_id), n(messages.len() as f64)]);
        Box::pin(std::future::ready(answer))
    }
}

impl TaskExecutionStore for World {
    fn update_execution_snapshot(
        &self,
        scope_key: &str,
        _: &ExecutionJournalSnapshot,
    ) -> Result<(), AppError> {
        self.asked(vec![s("snapshot"), s(scope_key)])
    }
}

fn trees(value: &Value) -> Vec<GoalTree> {
    items(value)
        .iter()
        .map(|ids| GoalTree {
            root_id: string(&item(ids, 0)),
            session_id: string(&item(ids, 1)),
            task_description: JsString::new(),
            nodes: GoalNodes::new(),
            created_at: 0.0,
            plan_summary: None,
        })
        .collect()
}

fn ids(trees: &[GoalTree]) -> Value {
    list(
        trees
            .iter()
            .map(|t| list(vec![s(&t.root_id), s(&t.session_id)]))
            .collect(),
    )
}

fn thrown(error: &SessionError) -> [Value; 2] {
    match error {
        SessionError::Js(error) => [s(&format!("{:?}", error.kind)), s(&error.message)],
        SessionError::Collaborator(error) => [s(&error.name), s(&error.message)],
        other => [s("Error"), s(&other.to_string())],
    }
}

fn gate_of(value: &Value) -> Option<InteractionGateState> {
    value.as_object()?;
    Some(InteractionGateState {
        kind: match string(value.get("kind")?).as_str() {
            "plan-review-required" => "plan-review-required",
            _ => "other",
        },
        reason: JsString::new(),
        requested_at: 0.0,
        blocks_write: true,
        plan_text: value.get("planText").map(text),
        requested_by: String::new(),
    })
}

/// `Map.set`: a key that is there keeps its place.
fn set<V>(map: &mut hashlink::LinkedHashMap<String, V>, key: String, value: V) {
    match map.get_mut(&key) {
        Some(held) => *held = value,
        None => {
            map.insert(key, value);
        }
    }
}

/// One step; the error is what its call threw.
async fn step(
    manager: &Rc<SessionManager>,
    world: &Rc<World>,
    deps: &SessionManagerDeps,
    step: &Value,
) -> Result<(), SessionError> {
    let journal = &world.journal;
    let (op, second, third, fourth) = (
        string(&item(step, 0)),
        item(step, 1),
        item(step, 2),
        item(step, 3),
    );
    let chat = string(&second);
    let held = || manager.get_or_create_session(&chat);
    match op.as_str() {
        "session" => {
            let session = held()?;
            let session = &mut *session.borrow_mut();
            session.messages = messages(third.get("messages").expect("messages"));
            if let Some(visible) = third.get("visible") {
                session.visible_messages = visible.as_array().map(|_| messages(visible));
            }
            if let Some(scope) = third.get("scope") {
                session.conversation_scope = Some(scope.clone());
            }
            if let Some(profile) = third.get("profile") {
                session.profile_key = Some(profile.clone());
            }
            if third.get("owner").is_some() {
                session.memory_owner_id = optional(third.get("owner"));
            }
            if let Some(idle) = third.get("idle") {
                session.last_activity = idle.as_number().map_or(f64::NAN, |i| date_now() - i);
            }
        }
        "fill" => {
            for i in 0..second.as_number().unwrap_or_default() as usize {
                manager.get_or_create_session(&format!("f-{i}"))?;
            }
        }
        "lock" => {
            let mut locks = manager.session_locks.borrow_mut();
            locks.insert(chat, start(async {}));
        }
        "unlock" => {
            manager.session_locks.borrow_mut().remove(&chat);
        }
        "goal" => {
            let tree = trees(&list(vec![list(vec![s(&chat)])])).remove(0);
            set(&mut deps.active_goal_trees.borrow_mut(), chat, tree);
        }
        "pend" => {
            set(
                &mut deps.pending_resume_trees.borrow_mut(),
                chat,
                trees(&third),
            );
        }
        "restore" => manager.restore_pending_resume_trees(&chat, trees(&third)),
        "take" => {
            let took = manager.take_pending_resume_trees(&chat, &string(&third));
            journal.push(vec![s("took"), ids(&took)]);
        }
        "cleanup" => {
            let expired = manager.cleanup_sessions(second.as_number())?;
            let expired = expired.iter().map(|c| s(c)).collect();
            journal.push(vec![s("expired"), list(expired)]);
        }
        "fail" => *world.fail.borrow_mut() = optional(Some(&second)),
        "stored" => *world.stored.borrow_mut() = second,
        "gate" => {
            *world.gate.borrow_mut() = gate_of(&second);
            let plan = manager.get_pending_plan_review_visible_text("c");
            journal.push(vec![s("plan"), or_null(plan.map(Value::String))]);
        }
        "boundary" => {
            let shown = manager.format_boundary_visible_text(&InteractionBoundaryDecision {
                kind: match chat.as_str() {
                    "plan_review" => InteractionBoundaryDecisionKind::PlanReview,
                    "blocked" => InteractionBoundaryDecisionKind::Blocked,
                    _ => InteractionBoundaryDecisionKind::FinalAnswer,
                },
                reason: "r".to_owned(),
                visible_text: third.as_str().cloned(),
                gate: None,
            });
            journal.push(vec![s("boundary"), or_null(shown.map(Value::String))]);
        }
        "execution" => {
            manager.persist_execution_memory(&chat, &ExecutionJournal::new(&JsString::new()))?;
        }
        "drop" => {
            let messages = held()?.borrow().messages.clone();
            let _ = manager.persist_session_to_memory(&chat, &messages, true, None, None)?;
        }
        "last" => {
            let session = held()?;
            let content = manager.extract_last_user_content(&session)?;
            let content = content.filter(|c| !matches!(c, Value::Undefined));
            let said = manager.extract_last_user_message(&session)?;
            journal.push(vec![s("last"), or_null(content), Value::String(said)]);
        }
        _ => {
            let session = held()?;
            let task: Task<Result<(), SessionError>> = if op == "persist" {
                let messages = session.borrow().messages.clone();
                let owner = fourth.as_object().map(|_| optional(fourth.get("userId")));
                let force = third.as_bool() == Some(true);
                manager.persist_session_to_memory(&chat, &messages, force, None, owner)?
            } else {
                let (manager, op, content) = (manager.clone(), op.clone(), text(&third));
                let last = fourth.as_str().map(|footer| FinalResponse {
                    footer: footer.to_string_lossy(),
                    response_attribution: ResponseAttribution {
                        instinct_ids: vec!["i-1".to_owned()],
                        warned_rules: Vec::new(),
                        run_id: None,
                        requester_user_id: None,
                    },
                });
                start(async move {
                    match op.as_str() {
                        "text" => {
                            manager
                                .send_visible_assistant_text(&chat, &session, &content)
                                .await
                        }
                        "notice" => {
                            manager
                                .send_visible_assistant_notice(&chat, &session, &content)
                                .await
                        }
                        _ => {
                            manager
                                .send_visible_assistant_markdown(&chat, &session, &content, last)
                                .await
                        }
                    }
                })
            };
            let count = match deps.sessions_dir {
                None => Some(ticks(&task).await),
                Some(_) => None,
            };
            let outcome = match task.await {
                Ok(()) => s("ok"),
                Err(error) => {
                    let [name, message] = thrown(&error);
                    list(vec![s("threw"), name, message])
                }
            };
            match count {
                Some(count) => journal.push(vec![s("ticks"), s(&op), n(count), outcome]),
                None => {
                    // What a file takes is the disk's affair: its log lines come first.
                    manager.dispose().await;
                    journal.push(vec![s("ended"), s(&op), outcome]);
                }
            }
        }
    }
    Ok(())
}

fn keys<V>(map: &hashlink::LinkedHashMap<String, V>) -> Value {
    list(map.keys().map(|k| s(k)).collect())
}

async fn life(journal: Rc<Journal>, input: &Value) -> Value {
    let options = input.get("options").expect("options");
    let folder = string(options.get("folder").expect("a folder"));
    let root = TempDir::new().expect("a folder");
    let dir = root.path();
    let taken = format!("{dir}/s");
    match folder.as_str() {
        "file" | "under" => std::fs::write(&taken, "x").expect("a file"),
        "made" => std::fs::create_dir(&taken).expect("a folder"),
        _ => {}
    }
    journal.start();
    let world = Rc::new(World {
        journal: journal.clone(),
        pill: flag(options, "pill"),
        fail: RefCell::default(),
        stored: RefCell::new(Value::Null),
        gate: RefCell::default(),
    });
    let store = world.clone();
    let memory = Memory {
        store: Some(Box::new(move |chat, summary, options| {
            let text = |t: &Option<JsString>| or_null(t.clone().map(Value::String));
            store.journal.push(vec![
                s("store"),
                s(chat),
                js(summary),
                text(&options.user_message),
                text(&options.assistant_message),
                or_null(options.user_id.as_deref().map(s)),
            ]);
            let answer = store.stored.borrow();
            if let Some(error) = answer.get("throws") {
                return Err(failure(error));
            }
            Ok(match answer.get("err") {
                Some(error) => Err(failure(error)),
                None => Ok("id".to_owned()),
            })
        })),
        ..Default::default()
    };
    let deps = SessionManagerDeps {
        channel: Rc::new(Channel(world.clone())),
        interaction_policy: world.clone(),
        memory_manager: flag(options, "memory").then(|| Rc::new(memory) as Rc<dyn IMemoryManager>),
        session_summarizer: flag(options, "summarizer")
            .then(|| world.clone() as Rc<dyn SessionSummarizer>),
        task_execution_store: flag(options, "execution")
            .then(|| world.clone() as Rc<dyn TaskExecutionStore>),
        sessions_dir: match folder.as_str() {
            "none" => None,
            "under" => Some(format!("{taken}/t")),
            _ => Some(taken),
        },
        ..support::deps()
    };
    let manager = SessionManager::new(deps.clone()).expect("a manager");
    for one in items(input.get("steps").expect("steps")) {
        if let Err(error) = step(&manager, &world, &deps, one).await {
            let [name, message] = thrown(&error);
            journal.push(vec![s("call"), s("threw"), name, message]);
        }
        let disposed = manager.dispose();
        if deps.sessions_dir.is_none() {
            let count = ticks(&disposed).await;
            journal.push(vec![s("disposed"), n(count)]);
        }
        disposed.await;
        let sessions = manager.sessions.borrow();
        let names: Vec<&String> = sessions.keys().collect();
        let shown = if let ([first, second, .., last], true) = (names.as_slice(), names.len() > 6) {
            list(vec![n(names.len() as f64), s(first), s(second), s(last)])
        } else {
            keys(&sessions)
        };
        let pending = deps.pending_resume_trees.borrow();
        let pending = pending.iter().map(|(k, v)| list(vec![s(k), ids(v)]));
        journal.push(vec![
            s("state"),
            shown,
            keys(&deps.active_goal_trees.borrow()),
            list(pending.collect()),
            keys(&manager.persist_time_map().borrow()),
        ]);
    }
    let out = sb_js::json::stringify(&list(journal.take())).expect("JSON");
    let mut random = Regex::new(r#"\.json\.[^'"\\]*\.tmp"#, "g").expect("a pattern");
    let out = random
        .replace(&support::masked_dir(&out, &dir), ".json.$$R.tmp")
        .expect("replaced");
    s(&out)
}

/// The refresher's collaborators: each answers for the round at hand.
struct Script {
    journal: Rc<Journal>,
    given: Value,
    at: Cell<usize>,
}

impl Script {
    fn round(&self) -> Value {
        item(self.given.get("rounds").expect("rounds"), self.at.get())
    }

    /// The answer of `source`, after its microtasks and its wait.
    fn answer(&self, source: &str) -> LocalFuture<'static, Result<Value, AppError>> {
        let answer = self.round().get(source).cloned().expect("an answer");
        let spent = start(async move {
            for _ in 0..number(&answer, "ticks") as usize {
                start(async {}).await;
            }
            if answer.get("wait").is_some() {
                let waited = Task::pending();
                let settle = waited.clone();
                sb_rt::set_timeout(number(&answer, "wait"), move || settle.settle(()));
                waited.await;
            }
            match answer.get("throws") {
                Some(message) => Err(AppError::new(string(message))),
                None => Ok(answer),
            }
        });
        Box::pin(async move { spent.await })
    }

    fn format(&self) -> String {
        string(self.given.get("format").expect("a format"))
    }
}

fn found(answer: &Value) -> Vec<JsString> {
    answer
        .get("found")
        .map(items)
        .unwrap_or_default()
        .iter()
        .map(text)
        .collect()
}

fn unused<T>() -> Result<T, AppError> {
    Err(AppError::new("not part of this test"))
}

fn shown(name: &str, results: &[SearchResult]) -> JsString {
    let mut out = JsString::from(format!("{name}("));
    for (index, result) in results.iter().enumerate() {
        if index > 0 {
            out.push_str("|");
        }
        out.push(&result.chunk.base.content);
    }
    out.push_str(")");
    out
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Script {
    async fn search(
        &self,
        _: &JsString,
        _: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let answer = self.answer("rag").await?;
        Ok(found(&answer).iter().map(support::found::chunk).collect())
    }

    fn format_context(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        if self.format() == "throws" {
            return Err(AppError::new("no format"));
        }
        Ok(shown("ctx", results))
    }

    /// It shows the first two, the second cut.
    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        (self.format() == "spans").then(|| {
            let mut included: Vec<SearchResult> = results.iter().take(2).cloned().collect();
            if let Some(second) = included.get_mut(1) {
                second.chunk.base.content = second.chunk.base.content.slice(0, Some(2));
            }
            let text = shown("spans", &included);
            if !flag(&self.given, "shows") {
                included.clear();
            }
            Ok(FormattedContext {
                text,
                included,
                dropped: results.iter().skip(2).cloned().collect(),
            })
        })
    }

    async fn initialize(&self) -> Result<(), AppError> {
        unused()
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        unused()
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        unused()
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        unused()
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        unused()
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unused()
    }
}

impl InsightSource for Script {
    fn get_insights_for_task(
        &self,
        _: JsString,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        self.journal
            .push(vec![s("user"), or_null(user_id.as_deref().map(s))]);
        let answer = self.answer("insights");
        Box::pin(async move {
            let answer = answer.await?;
            Ok(InsightResult {
                insights: found(&answer),
                matched_instinct_ids: items(answer.get("ids").expect("ids"))
                    .iter()
                    .map(string)
                    .collect(),
            })
        })
    }
}

impl Emit<LearningEvent> for Script {
    fn emit(&self, event: &LearningEvent) {
        self.journal.push(match event {
            LearningEvent::MemoryReRetrieved(e) => vec![
                s("memory:re_retrieved"),
                s(match e.reason {
                    ReRetrievalReason::TopicShift => "topic_shift",
                    _ => "periodic",
                }),
                n(e.new_memory_count),
                n(e.new_rag_count),
                n(e.new_insight_count),
                n(e.retrieval_number),
                Value::Null,
            ],
            LearningEvent::MemoryTopicShifted(e) => {
                let mut out = vec![Value::Null; 6];
                out.insert(0, s("memory:topic_shifted"));
                out.truncate(6);
                out.push(n(e.cosine_distance));
                out
            }
            _ => vec![s("another event")],
        });
    }
}

fn result_of(result: RefreshResult) -> Value {
    let texts = |v: Vec<JsString>| list(v.into_iter().map(Value::String).collect());
    object(vec![
        ("triggered", Some(Value::Bool(result.triggered))),
        ("reason", Some(s(result.reason.as_str()))),
        (
            "newMemoryContext",
            result.new_memory_context.map(Value::String),
        ),
        ("newRagContext", result.new_rag_context.map(Value::String)),
        ("newInsights", result.new_insights.map(texts)),
        (
            "newInstinctIds",
            result
                .new_instinct_ids
                .map(|v| list(v.iter().map(|i| s(i)).collect())),
        ),
        ("retrievalNumber", Some(n(result.retrieval_number))),
    ])
}

async fn retrieval(journal: Rc<Journal>, input: &Value) -> Value {
    journal.start();
    let script = Rc::new(Script {
        journal: journal.clone(),
        given: input.clone(),
        at: Cell::new(0),
    });
    let has = |what: &str| {
        items(input.get("has").expect("has"))
            .iter()
            .any(|h| string(h) == what)
    };
    let asked = script.clone();
    let memory = Memory {
        answer: Some(Box::new(move |options| {
            let scope = options.base.scope.clone().map(|scope| {
                object(vec![
                    ("userId", scope.user_id.as_deref().map(s)),
                    ("chatId", scope.chat_id.as_deref().map(s)),
                    ("projectId", scope.project_id.as_deref().map(s)),
                ])
            });
            asked.journal.push(vec![s("scope"), or_null(scope)]);
            let answer = asked.answer("memory");
            Box::pin(async move {
                let answer = answer.await?;
                Ok(if flag(&answer, "err") {
                    Err(AppError::new("no"))
                } else {
                    Ok(found(&answer).iter().map(support::found::entry).collect())
                })
            })
        })),
        ..Default::default()
    };
    let config = input.get("config").expect("config");
    let identity = input.get("identity").expect("identity");
    let refresher = MemoryRefresher::new(
        config_of(config),
        MemoryRefresherDeps {
            chat_id: optional(identity.get("chatId")),
            user_id: optional(identity.get("userId")),
            project_id: optional(identity.get("projectId")),
            memory_manager: has("memory").then(|| Rc::new(memory) as Rc<dyn IMemoryManager>),
            rag_pipeline: has("rag").then(|| script.clone() as Rc<dyn IRAGPipeline>),
            instinct_retriever: has("insights").then(|| script.clone() as Rc<dyn InsightSource>),
            event_bus: Some(script.clone()),
            ..Default::default()
        },
    );
    let seeds: Vec<JsString> = items(input.get("seeds").expect("seeds"))
        .iter()
        .map(text)
        .collect();
    refresher.seed_content_hashes(&seeds);
    for at in 0..items(input.get("rounds").expect("rounds")).len() {
        script.at.set(at);
        let round = script.round();
        let call = round.get("call").expect("a call");
        let iteration = number(call, "iteration");
        let reason = match optional(call.get("reason")).as_deref() {
            Some("topic_shift") => RefreshReason::TopicShift,
            _ => RefreshReason::Periodic,
        };
        let distance = call.get("distance").and_then(Value::as_number);
        let chat = optional(call.get("chat"));
        let refreshing = refresher.clone();
        let task = start(async move {
            refreshing
                .refresh(
                    "q".into(),
                    "s".to_owned(),
                    Some(reason),
                    Some(iteration),
                    distance,
                    chat,
                )
                .await
        });
        let count = ticks(&task).await;
        let result = result_of(task.await.expect("an answer"));
        journal.sync();
        journal.push(vec![n(count), result]);
        // What lost the race goes on, and must change nothing.
        let waited = Task::pending();
        let settle = waited.clone();
        sb_rt::set_timeout(60.0, move || settle.settle(()));
        waited.await;
        let next = refresher
            .should_refresh(iteration + 1.0, &"c".into(), "s")
            .await
            .expect("an answer");
        let next = object(vec![
            ("should", Some(Value::Bool(next.should))),
            ("reason", Some(s(next.reason.as_str()))),
        ]);
        journal.push(vec![s("next"), next]);
    }
    s(&sb_js::json::stringify(&list(journal.take())).expect("JSON"))
}

fn config_of(config: &Value) -> ReRetrievalConfig {
    ReRetrievalConfig {
        enabled: flag(config, "enabled"),
        interval: number(config, "interval"),
        topic_shift_enabled: flag(config, "topicShiftEnabled"),
        topic_shift_threshold: number(config, "topicShiftThreshold"),
        max_re_retrievals: number(config, "maxReRetrievals"),
        timeout_ms: number(config, "timeoutMs"),
        memory_limit: number(config, "memoryLimit"),
        rag_top_k: number(config, "ragTopK"),
    }
}

/// Answers each `embed` with what the script holds for the call at hand.
struct Embedder {
    journal: Rc<Journal>,
    answers: Value,
    at: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "scripted".to_owned()
    }
    fn dimensions(&self) -> f64 {
        3.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let texts = texts.into_iter().map(Value::String).collect();
        self.journal.push(vec![s("embed"), list(texts)]);
        let answer = item(&self.answers, self.at.get());
        for _ in 0..number(&answer, "ticks") as usize {
            start(async {}).await;
        }
        if let Some(message) = answer.get("throws") {
            return Err(AppError::new(string(message)));
        }
        let vectors = items(answer.get("embeddings").expect("embeddings"));
        Ok(EmbeddingBatch {
            embeddings: vectors
                .iter()
                .map(|v| items(v).iter().filter_map(Value::as_number).collect())
                .collect(),
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

async fn shift(journal: Rc<Journal>, input: &Value) -> Value {
    journal.start();
    let answers = input.get("answers").expect("answers").clone();
    let calls = items(&answers).len();
    let embedder = Rc::new(Embedder {
        journal: journal.clone(),
        answers,
        at: Cell::new(0),
    });
    let refresher = MemoryRefresher::new(
        config_of(input.get("config").expect("config")),
        MemoryRefresherDeps {
            embedding_provider: Some(embedder.clone()),
            ..Default::default()
        },
    );
    for at in 0..calls {
        embedder.at.set(at);
        let asked = refresher.clone();
        let task =
            start(async move { asked.should_refresh(at as f64, &"words".into(), "s").await });
        let count = ticks(&task).await;
        let answer = task.await.expect("an answer");
        journal.sync();
        let answer = object(vec![
            ("should", Some(Value::Bool(answer.should))),
            ("reason", Some(s(answer.reason.as_str()))),
            ("cosineDistance", answer.cosine_distance.map(n)),
        ]);
        journal.push(vec![n(count), answer]);
    }
    s(&sb_js::json::stringify(&list(journal.take())).expect("JSON"))
}

/// What the original meets on Windows where the folder is a file: the promised recursive
/// `mkdir` names the file in the way, and an `open` below it finds no path.
fn as_on_windows(value: &Value) -> Value {
    let Some(log) = value.as_str() else {
        return value.clone();
    };
    let log = log
        .to_string_lossy()
        .replace("mkdir '$D/s/t'", "mkdir '$D/s'")
        .replace(
            "ENOTDIR: not a directory, open",
            "ENOENT: no such file or directory, open",
        );
    s(&log)
}

#[test]
fn the_recorded_lives_replay() {
    let path = std::env::var_os("SB_LIFE_FIXTURE").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-session/W6-SESS/life.json")
        },
        PathBuf::from,
    );
    let log = TempDir::new().expect("a folder");
    sb_log::create_logger("debug", &format!("{}/strada.log", log.path())).expect("a logger");
    let journal = Rc::new(Journal::default());
    let mut cases = load_here(&path).expect("the fixture");
    if cfg!(windows) {
        for case in &mut cases {
            if let Outcome::Ok(value) = &mut case.expect {
                *value = as_on_windows(value);
            }
        }
    }
    let report = sb_replay::replay(&cases, |case: &Case| {
        let (op, input, journal) = (case.op.clone(), case.input.clone(), journal.clone());
        let ran = sb_rt::run(async move {
            sb_rt::use_virtual_time();
            match op.as_str() {
                "life" => life(journal, &input).await,
                "shift" => shift(journal, &input).await,
                _ => retrieval(journal, &input).await,
            }
        });
        Outcome::Ok(ran.expect("the run"))
    });
    assert!(report.failed == 0, "{}: {report}", path.display());
}
