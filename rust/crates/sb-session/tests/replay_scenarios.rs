//! The session manager and the memory refresher against scenarios recorded from the original
//! (`fixtures/sb-session/W6-SESS/scenarios.ts`): collaborator calls, log lines and session files,
//! in their order. `SB_FIXTURE` replays another recording.

mod support;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::core::event_bus::{LearningEvent, ReRetrievalReason};
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::{ConversationMemoryEntry, MemoryEntry, NewMemoryEntry};
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::{
    ChatSearchOptions, PaginatedRetrievalResult, RetrievalMode, RetrievalOptions, RetrievalResult,
    SemanticSearchOptions,
};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::agents::instinct_retriever::InsightResult;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::{Emit, date_now, pass_virtual_time};
use sb_session::agents::memory_refresher::{
    InsightSource, MemoryRefresher, MemoryRefresherDeps, RefreshReason,
};
use sb_session::agents::orchestrator_session_manager::{
    SessionManager, SessionManagerDeps, SessionSummarizer,
};
use support::{listed, object};

/// The calls and log lines, in the order they happened.
#[derive(Default)]
struct Journal {
    entries: RefCell<Vec<Value>>,
    marks: Cell<u64>,
}

impl Journal {
    fn marker(&self) -> String {
        format!("##mark {}", self.marks.get())
    }

    /// Take over what was logged since the last mark, then make a new one.
    fn sync(&self) {
        let logger = sb_log::logger().expect("a logger");
        let ring = logger.ring_buffer();
        let mark = JsString::from(self.marker().as_str());
        if let Some(at) = ring.iter().rposition(|e| e.message == mark) {
            for entry in ring.iter().skip(at + 1) {
                let level = format!("{:?}", entry.level).to_lowercase();
                self.entries.borrow_mut().push(Value::Array(vec![
                    "log".into(),
                    Value::from(level.as_str()),
                    Value::String(entry.message.clone()),
                    entry.meta.clone().map_or(Value::Null, Value::Object),
                ]));
            }
        }
        self.marks.set(self.marks.get() + 1);
        logger.debug(self.marker().as_str(), None).expect("a mark");
    }

    fn push(&self, items: Vec<Value>) {
        self.sync();
        self.entries.borrow_mut().push(Value::Array(items));
    }

    fn start(&self) {
        self.sync();
        self.entries.borrow_mut().clear();
    }

    fn take(&self) -> Vec<Value> {
        self.sync();
        std::mem::take(&mut self.entries.borrow_mut())
    }
}

fn s(text: &str) -> Value {
    Value::from(text)
}

fn js(text: &JsString) -> Value {
    Value::String(text.clone())
}

fn optional(text: Option<&str>) -> Value {
    text.map_or(Value::Null, Value::from)
}

fn n(value: f64) -> Value {
    Value::Number(value)
}

struct Channel(Rc<Journal>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Channel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0.push(vec![s("sendText"), s(chat_id), js(text)]);
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0
            .push(vec![s("sendMarkdown"), s(chat_id), js(markdown)]);
        Ok(())
    }
}

struct Summarizer(Rc<Journal>);

impl SessionSummarizer for Summarizer {
    fn summarize_and_update_profile(
        &self,
        chat_id: String,
        messages: Vec<ConversationMessage>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let roles = messages
            .iter()
            .map(|m| match m {
                ConversationMessage::Assistant(_) => s("assistant"),
                _ => s("user"),
            })
            .collect();
        self.0
            .push(vec![s("summarize"), s(&chat_id), Value::Array(roles)]);
        Box::pin(async { Ok(()) })
    }
}

/// `store` answers as the last `outcome` step said; `retrieve` as the refresher script says.
struct Memory {
    journal: Rc<Journal>,
    outcome: Rc<RefCell<String>>,
    answers: Option<Rc<Answers>>,
}

fn unused<T>() -> T {
    panic!("the session modules do not call this")
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Memory {
    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        let options = options.unwrap_or_default();
        let text = |t: Option<JsString>| t.map_or(Value::Null, Value::String);
        self.journal.push(vec![
            s("store"),
            s(chat_id),
            js(summary),
            text(options.user_message),
            text(options.assistant_message),
            optional(options.user_id.as_deref()),
        ]);
        let error = |name: &str, message: &str| {
            let mut error = AppError::new(message.to_owned());
            error.name = name.to_owned();
            error
        };
        match self.outcome.borrow().as_str() {
            "throw" => Err(error("Error", "store exploded")),
            "err" => Ok(Err(error("RangeError", "full"))),
            _ => Ok(Ok("id".to_owned())),
        }
    }

    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        let query = match &options.mode {
            RetrievalMode::Text(mode) => js(&mode.query),
            _ => s("not a text query"),
        };
        let scope = options.base.scope.clone().unwrap_or_default();
        self.journal.push(vec![
            s("retrieve"),
            query,
            options.base.limit.map_or(Value::Null, n),
            options.base.min_score.map_or(Value::Null, n),
            optional(scope.user_id.as_deref()),
            optional(scope.chat_id.as_deref()),
            optional(scope.project_id.as_deref()),
        ]);
        self.answers.as_ref().expect("a script").fail("memory")?;
        Ok(Ok(Vec::new()))
    }

    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        unused()
    }
    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        unused()
    }
    async fn cache_analysis(
        &self,
        _: StradaProjectAnalysis,
        _: &str,
        _: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        unused()
    }
    async fn get_cached_analysis(
        &self,
        _: &str,
        _: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        unused()
    }
    async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
        unused()
    }
    async fn get_chat_history(
        &self,
        _: &str,
        _: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unused()
    }
    async fn store_note(
        &self,
        _: &JsString,
        _: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unused()
    }
    async fn store_error(
        &self,
        _: &AppError,
        _: StoreErrorContext,
        _: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unused()
    }
    async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
        unused()
    }
    async fn store_entry(&self, _: NewMemoryEntry) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unused()
    }
    async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unused()
    }
    async fn update_entry(
        &self,
        _: &str,
        _: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unused()
    }
    async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
        unused()
    }
    async fn retrieve_paginated(
        &self,
        _: RetrievalOptions,
        _: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unused()
    }
    async fn retrieve_semantic(
        &self,
        _: &JsString,
        _: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unused()
    }
    async fn retrieve_from_chat(
        &self,
        _: &str,
        _: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unused()
    }
    async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
        unused()
    }
    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unused()
    }
    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        unused()
    }
    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        unused()
    }
    async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
        unused()
    }
    async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
        unused()
    }
}

/// The scripted answers, taken in turn.
struct Answers {
    given: Vec<String>,
    turn: Cell<usize>,
}

impl Answers {
    fn next(&self) -> String {
        let at = self.turn.get();
        self.turn.set(at + 1);
        self.given[at % self.given.len()].clone()
    }

    fn fail(&self, what: &str) -> Result<String, AppError> {
        let answer = self.next();
        if answer == "throw" {
            return Err(AppError::new(format!("{what} failed")));
        }
        Ok(answer)
    }
}

struct Script {
    journal: Rc<Journal>,
    answers: Rc<Answers>,
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Script {
    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let options = options.unwrap_or_default();
        self.journal.push(vec![
            s("search"),
            js(query),
            options.top_k.map_or(Value::Null, n),
            options.min_score.map_or(Value::Null, n),
        ]);
        self.answers.fail("rag")?;
        Ok(Vec::new())
    }

    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(JsString::new())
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

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Script {
    fn name(&self) -> String {
        "scripted".to_owned()
    }

    fn dimensions(&self) -> f64 {
        2.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.journal.push(vec![
            s("embed"),
            Value::Array(texts.iter().map(js).collect()),
        ]);
        let vector = match self.answers.fail("embed")?.as_str() {
            "ok" => vec![1.0, 0.0],
            "far" => vec![0.0, 1.0],
            "long" => vec![1.0, 0.0, 0.0],
            _ => Vec::new(),
        };
        Ok(EmbeddingBatch {
            embeddings: vec![vector],
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

impl InsightSource for Script {
    fn get_insights_for_task(
        &self,
        task: JsString,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        self.journal
            .push(vec![s("insights"), js(&task), optional(user_id.as_deref())]);
        let result = self.answers.fail("insights").map(|answer| InsightResult {
            insights: vec![
                JsString::from(answer.as_str()),
                JsString::from(format!("{answer} too").as_str()),
            ],
            matched_instinct_ids: vec!["i-1".to_owned()],
        });
        Box::pin(async { result })
    }
}

impl Emit<LearningEvent> for Script {
    fn emit(&self, event: &LearningEvent) {
        let (name, payload) = match event {
            LearningEvent::MemoryReRetrieved(e) => (
                "memory:re_retrieved",
                object(vec![
                    ("sessionId", Some(s(&e.session_id))),
                    (
                        "reason",
                        Some(s(match e.reason {
                            ReRetrievalReason::TopicShift => "topic_shift",
                            _ => "periodic",
                        })),
                    ),
                    ("newMemoryCount", Some(n(e.new_memory_count))),
                    ("newRagCount", Some(n(e.new_rag_count))),
                    ("newInsightCount", Some(n(e.new_insight_count))),
                    ("durationMs", Some(n(e.duration_ms))),
                    ("retrievalNumber", Some(n(e.retrieval_number))),
                    ("timestamp", Some(n(e.timestamp))),
                ]),
            ),
            LearningEvent::MemoryTopicShifted(e) => (
                "memory:topic_shifted",
                object(vec![
                    ("sessionId", Some(s(&e.session_id))),
                    ("cosineDistance", Some(n(e.cosine_distance))),
                    ("threshold", Some(n(e.threshold))),
                    ("previousTopic", Some(js(&e.previous_topic))),
                    ("currentTopic", Some(js(&e.current_topic))),
                    ("timestamp", Some(n(e.timestamp))),
                ]),
            ),
            _ => ("another event", Value::Null),
        };
        self.journal.push(vec![s("emit"), s(name), payload]);
    }
}

fn item(value: &Value, at: usize) -> Value {
    value
        .as_array()
        .and_then(|a| a.get(at).cloned())
        .unwrap_or(Value::Undefined)
}

fn text_of(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn string_of(value: &Value) -> String {
    text_of(value).to_string_lossy()
}

async fn manage(journal: Rc<Journal>, input: &Value) -> Value {
    let options = input.get("options").expect("options");
    let flag = |key: &str| options.get(key).and_then(Value::as_bool) == Some(true);
    let folder = sb_replay::TempDir::new().expect("a folder");
    let dir = folder.path();
    let sessions = format!("{dir}/sessions");
    let outcome = Rc::new(RefCell::new("ok".to_owned()));
    journal.start();
    let manager = SessionManager::new(SessionManagerDeps {
        channel: Rc::new(Channel(journal.clone())),
        session_summarizer: flag("summarizer")
            .then(|| Rc::new(Summarizer(journal.clone())) as Rc<dyn SessionSummarizer>),
        memory_manager: flag("memory").then(|| {
            Rc::new(Memory {
                journal: journal.clone(),
                outcome: outcome.clone(),
                answers: None,
            }) as Rc<dyn IMemoryManager>
        }),
        sessions_dir: Some(sessions.clone()),
        ..support::deps()
    })
    .expect("a manager");
    let file = |name: &str| format!("{sessions}/{name}");

    for step in input
        .get("steps")
        .and_then(Value::as_array)
        .unwrap_or_default()
    {
        let op = string_of(&item(step, 0));
        let chat = string_of(&item(step, 1));
        let third = item(step, 2);
        // A long file content is written down as its length.
        let content = match third.get("repeat").and_then(Value::as_number) {
            Some(length) => JsString::from("x".repeat(length as usize).as_str()),
            None => text_of(&third),
        };
        let session = || manager.get_or_create_session(&chat).expect("a session");
        match op.as_str() {
            "user" => manager.append_visible_user_message(&session(), Value::String(content)),
            "assistant" => manager.append_visible_assistant_message(&session(), &content),
            "text" => manager
                .send_visible_assistant_text(&chat, &session(), &content)
                .await
                .expect("sent"),
            "markdown" => manager
                .send_visible_assistant_markdown(&chat, &session(), &content, None)
                .await
                .expect("sent"),
            "notice" => {
                let held = session();
                manager
                    .send_visible_assistant_notice(&chat, &held, &content)
                    .await
                    .expect("sent");
            }
            "persist" => {
                let held = session();
                held.borrow_mut().memory_owner_id =
                    item(step, 4).as_str().map(JsString::to_string_lossy);
                let messages = held.borrow().messages.clone();
                let force = third.as_bool() == Some(true);
                manager
                    .persist_session_to_memory(&chat, &messages, force, None, None)
                    .await
                    .expect("persisted");
            }
            "outcome" => *outcome.borrow_mut() = chat.clone(),
            "pass" => pass_virtual_time(item(step, 1).as_number().unwrap_or_default() as u64),
            "cleanup" => {
                let expired = manager
                    .cleanup_sessions(item(step, 1).as_number())
                    .expect("cleaned");
                let expired = expired.iter().map(|c| s(c)).collect();
                journal.push(vec![s("expired"), Value::Array(expired)]);
            }
            "open" => {
                let messages = listed(&session().borrow().messages);
                journal.push(vec![s("opened"), messages]);
            }
            "put" => {
                if std::path::Path::new(&sessions).exists() {
                    std::fs::write(file(&chat), content.to_string_lossy()).expect("written");
                }
            }
            "age" => {
                if let Ok(held) = std::fs::File::options().write(true).open(file(&chat)) {
                    let age = third.as_number().unwrap_or_default();
                    let at = UNIX_EPOCH + Duration::from_millis((date_now() - age) as u64);
                    held.set_modified(at).expect("aged");
                }
            }
            "sweep" => manager.cleanup_stale_sessions().expect("swept"),
            "reopen" => {
                manager.sessions.borrow_mut().remove(&chat);
                let messages = listed(&session().borrow().messages);
                journal.push(vec![s("restored"), messages]);
            }
            other => panic!("unknown step {other}"),
        }
        manager.dispose().await;
    }

    let files = match std::fs::read_dir(&sessions) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .map(|e| {
                    e.expect("an entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            names.sort();
            Value::Array(
                names
                    .iter()
                    .map(|name| {
                        let held = std::fs::read_to_string(file(name)).expect("a file");
                        Value::Array(vec![s(name), s(&held)])
                    })
                    .collect(),
            )
        }
        Err(_) => Value::Null,
    };
    let log = Value::Array(journal.take());
    let out = object(vec![("log", Some(log)), ("files", Some(files))]);
    let out = sb_js::json::stringify(&out).expect("JSON");
    Value::from(mask_times(&out.replace(&dir, "$D")).as_str())
}

/// The ISO times of session files and the event timestamps, which follow the clock.
fn mask_times(text: &str) -> String {
    let iso = sb_js::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "g");
    let stamp = sb_js::Regex::new(r#"(timestamp\\?":)\d+"#, "g");
    let out = iso
        .expect("a pattern")
        .replace(text, "$$T")
        .expect("replaced");
    stamp
        .expect("a pattern")
        .replace(&out, "$10")
        .expect("replaced")
}

async fn refresh(journal: Rc<Journal>, script: &Value) -> Value {
    let config = script.get("config").expect("config");
    let number = |key: &str| {
        config
            .get(key)
            .and_then(Value::as_number)
            .unwrap_or_default()
    };
    let flag = |key: &str| config.get(key).and_then(Value::as_bool) == Some(true);
    let answers = Rc::new(Answers {
        given: script
            .get("answers")
            .and_then(Value::as_array)
            .expect("answers")
            .iter()
            .map(string_of)
            .collect(),
        turn: Cell::new(0),
    });
    let held = |key: &str| {
        script
            .get(key)
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
    };
    let collaborator = Rc::new(Script {
        journal: journal.clone(),
        answers: answers.clone(),
    });
    journal.start();
    let refresher = MemoryRefresher::new(
        ReRetrievalConfig {
            enabled: flag("enabled"),
            interval: number("interval"),
            topic_shift_enabled: flag("topicShiftEnabled"),
            topic_shift_threshold: number("topicShiftThreshold"),
            max_re_retrievals: number("maxReRetrievals"),
            timeout_ms: number("timeoutMs"),
            memory_limit: number("memoryLimit"),
            rag_top_k: number("ragTopK"),
        },
        MemoryRefresherDeps {
            chat_id: held("chatId"),
            user_id: held("userId"),
            instinct_owner: None,
            project_id: None,
            memory_manager: Some(Rc::new(Memory {
                journal: journal.clone(),
                outcome: Rc::default(),
                answers: Some(answers),
            })),
            rag_pipeline: Some(collaborator.clone()),
            instinct_retriever: Some(collaborator.clone()),
            embedding_provider: Some(collaborator.clone()),
            event_bus: Some(collaborator),
        },
    );
    for call in script
        .get("calls")
        .and_then(Value::as_array)
        .unwrap_or_default()
    {
        let at = |i| item(call, i);
        let answer = if string_of(&at(0)) == "should" {
            let result = refresher
                .should_refresh(
                    at(1).as_number().unwrap_or_default(),
                    &text_of(&at(2)),
                    &string_of(&at(3)),
                )
                .await
                .expect("an answer");
            object(vec![
                ("should", Some(Value::Bool(result.should))),
                ("reason", Some(s(result.reason.as_str()))),
                ("cosineDistance", result.cosine_distance.map(n)),
            ])
        } else {
            let reason = match at(3).as_str().map(JsString::to_string_lossy).as_deref() {
                Some("periodic") => Some(RefreshReason::Periodic),
                Some("topic_shift") => Some(RefreshReason::TopicShift),
                _ => None,
            };
            let result = refresher
                .refresh(
                    text_of(&at(1)),
                    string_of(&at(2)),
                    reason,
                    at(4).as_number(),
                    at(5).as_number(),
                    at(6).as_str().map(JsString::to_string_lossy),
                )
                .await
                .expect("an answer");
            object(vec![
                ("triggered", Some(Value::Bool(result.triggered))),
                ("reason", Some(s(result.reason.as_str()))),
                (
                    "newMemoryContext",
                    result.new_memory_context.map(Value::String),
                ),
                ("newRagContext", result.new_rag_context.map(Value::String)),
                (
                    "newInsights",
                    result
                        .new_insights
                        .map(|v| Value::Array(v.into_iter().map(Value::String).collect())),
                ),
                (
                    "newInstinctIds",
                    result
                        .new_instinct_ids
                        .map(|v| Value::Array(v.iter().map(|i| s(i)).collect())),
                ),
                ("durationMs", Some(n(result.duration_ms))),
                ("retrievalNumber", Some(n(result.retrieval_number))),
            ])
        };
        journal.push(vec![s("answer"), answer]);
    }
    let out = sb_js::json::stringify(&Value::Array(journal.take())).expect("JSON");
    Value::from(mask_times(&out).as_str())
}

#[test]
fn the_recorded_scenarios_replay() {
    let path = std::env::var_os("SB_FIXTURE").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-session/W6-SESS/scenarios.json")
        },
        PathBuf::from,
    );
    let log = sb_replay::TempDir::new().expect("a folder");
    let log_file = format!("{}/strada.log", log.path());
    sb_log::create_logger("debug", &log_file).expect("a logger");
    let cases = sb_replay::load_here(&path).expect("the fixture");
    let journal = Rc::new(Journal::default());
    // Every case runs first, each in a runtime of its own so that the clock of one does not run
    // on into the next; the comparison follows.
    let ran = Rc::new(RefCell::new(std::collections::BTreeMap::new()));
    for case in &cases {
        let (name, op, input) = (case.name.clone(), case.op.clone(), case.input.clone());
        let (outcomes, journal) = (ran.clone(), journal.clone());
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            let value = match op.as_str() {
                "manager" => manage(journal, &input).await,
                _ => refresh(journal, &input).await,
            };
            outcomes.borrow_mut().insert(name, value);
        })
        .expect("the run");
    }
    assert_replay(&path, |case: &Case| {
        let value = ran.borrow().get(&case.name).cloned().expect("it ran");
        if std::env::var("SB_SHOW").is_ok_and(|v| v == case.name) {
            println!("GOT {}", value.as_str().expect("text").to_string_lossy());
        }
        Outcome::Ok(value)
    });
}
