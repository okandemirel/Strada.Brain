//! `orchestrator-integration.test.ts`: background runs through the runner seam and interactive
//! turns through `handle_message`.

#![allow(clippy::unwrap_used, clippy::unimplemented, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunMode;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::*;
use sb_contracts::rag::traits::*;
use sb_contracts::rag::types::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::file_memory_manager::FileMemoryManager;
use sb_replay::TempDir;
use sb_rt::{AbortController, CancelReason};
use sb_tools::agents::tools::memory_search::MemorySearchTool;

fn orch_with(
    model: &Rc<Model>,
    tools: Vec<Rc<dyn ITool>>,
    channel: &Rc<Chan>,
    project: &str,
    change: impl FnOnce(&mut sb_agent::agents::orchestrator::OrchestratorOptions),
) -> Rc<Orchestrator> {
    let mut opts = options(model, tools, channel, project);
    change(&mut opts);
    Orchestrator::new(opts).unwrap()
}

/// The set-up most cases share: `file_read` and a provider with these replies.
struct Setup {
    model: Rc<Model>,
    channel: Rc<Chan>,
    tool: Rc<Mock>,
    project: TempDir,
}

fn setup(chat: Script) -> Setup {
    Setup {
        model: Model::new(chat),
        channel: Rc::default(),
        tool: Mock::new("file_read"),
        project: TempDir::new().unwrap(),
    }
}

impl Setup {
    fn orch(
        &self,
        change: impl FnOnce(&mut sb_agent::agents::orchestrator::OrchestratorOptions),
    ) -> Rc<Orchestrator> {
        orch_with(
            &self.model,
            vec![self.tool.clone()],
            &self.channel,
            &self.project.path(),
            change,
        )
    }
}

fn abort() -> AbortController {
    AbortController::new()
}

#[test]
fn completes_a_simple_task_through_paor_cycle() {
    run(async {
        let s = setup(queued(
            vec![
                text_reply("Plan: read all files"),
                tool_reply("Reading first file...", "file_read"),
                tool_reply("Reading second file...", "file_read"),
                tool_reply("Reading third file...", "file_read"),
                text_reply("Analysis complete.\n**DONE**"),
            ],
            Some(approval()),
        ));
        let orch = s.orch(|_| {});
        let (result, _) = work(
            &orch,
            request("Analyze the project files", "bg-e2e-1"),
            &abort(),
        )
        .await;
        assert!(!result.final_text.is_empty());
        assert_eq!(s.tool.run_count(), 3);
        assert!(s.model.calls() >= 5);
        orch.dispose().await;
    });
}

#[test]
fn handles_task_cancellation_via_abort_signal() {
    run(async {
        let controller = Rc::new(abort());
        let cancel = controller.clone();
        let reply = tool_reply("Working...", "file_read");
        let s = setup(Box::new(move |_| {
            cancel.abort(sb_rt::AbortReason::Aborted);
            Some(Ok(reply.clone()))
        }));
        let orch = s.orch(|_| {});
        let (result, _) = work(
            &orch,
            request("Long running task", "bg-cancel-1"),
            &controller,
        )
        .await;
        assert_eq!(result.cancel_reason, Some(CancelReason::UserCancel));
        assert!(
            result
                .reason
                .as_deref()
                .unwrap()
                .to_lowercase()
                .contains("cancel"),
            "{:?}",
            result.reason
        );
        assert!(s.model.calls() <= 2);
        orch.dispose().await;
    });
}

#[test]
fn emits_progress_signals_during_execution() {
    run(async {
        let s = setup(queued(
            vec![
                text_reply("Plan: analyze the code"),
                tool_reply("Step 1", "file_read"),
                tool_reply("Step 2", "file_read"),
                text_reply("Done with analysis."),
            ],
            Some(approval()),
        ));
        let orch = s.orch(|_| {});
        let (_, events) = work(&orch, request("Analyze code", "bg-progress-1"), &abort()).await;
        assert!(!events.is_empty());
        let typed: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                ProgressInput::Event(event) => Some(event.body.event_type().to_string()),
                ProgressInput::Update(_) => None,
            })
            .collect();
        assert!(!typed.is_empty());
        assert!(
            typed
                .iter()
                .any(|t| t == "tool.started" || t == "tool.finished"),
            "{typed:?}"
        );
        orch.dispose().await;
    });
}

#[test]
fn returns_visible_text_on_simple_end_turn_without_tool_calls() {
    run(async {
        let s = setup(queued(
            vec![
                text_reply("Plan: check the build config and answer."),
                text_reply("Here is your answer: the build config looks correct."),
            ],
            None,
        ));
        let orch = s.orch(|_| {});
        let (result, _) = work(
            &orch,
            request("Is the build config correct?", "bg-simple-1"),
            &abort(),
        )
        .await;
        assert!(result.final_text.to_string_lossy().contains("build config"));
        assert_eq!(s.model.calls(), 2);
        orch.dispose().await;
    });
}

/// A memory that answers `first` once and `after` from then on, and keeps what is stored.
#[derive(Default)]
struct Recall {
    first: RefCell<Option<&'static str>>,
    after: Option<&'static str>,
    retrieved: Cell<u32>,
    /// The transcript, user message and assistant message of each `storeConversation`.
    stored: RefCell<Vec<(String, String, String)>>,
}

impl Recall {
    fn new(first: &'static str, after: &'static str) -> Rc<Self> {
        Rc::new(Self {
            first: RefCell::new(Some(first)),
            after: Some(after),
            ..Self::default()
        })
    }
}

fn found(content: &str, score: f64) -> RetrievalResult {
    RetrievalResult {
        entry: MemoryEntry {
            base: MemoryEntryBase {
                id: format!("m-{content}"),
                content: js(content),
                created_at: 0.0,
                last_accessed_at: None,
                access_count: 0.0,
                tags: Vec::new(),
                importance: MemoryImportance::Medium,
                archived: false,
                embedding: None,
                metadata: Object::new(),
                chat_id: None,
                user_id: None,
                project_id: None,
                shared: None,
                unified: None,
                read_from: Object::new(),
            },
            body: MemoryEntryBody::Note(NoteFields {
                kind: NoteKind::Note,
                title: None,
                source: js(""),
            }),
        },
        score,
        match_reason: None,
        matched_terms: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Recall {
    async fn retrieve(
        &self,
        _: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        self.retrieved.set(self.retrieved.get() + 1);
        let content = self.first.borrow_mut().take().or(self.after);
        Ok(MemoryResult::Ok(
            content.map(|c| found(c, 0.9)).into_iter().collect(),
        ))
    }

    async fn store_conversation(
        &self,
        _: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        let options = options.unwrap_or_default();
        let text = |v: &Option<JsString>| v.as_ref().map(JsString::to_string_lossy);
        self.stored.borrow_mut().push((
            summary.to_string_lossy(),
            text(&options.user_message).unwrap_or_default(),
            text(&options.assistant_message).unwrap_or_default(),
        ));
        Ok(MemoryResult::Ok("m".to_owned()))
    }

    async fn get_cached_analysis(
        &self,
        _: &str,
        _: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        Ok(MemoryResult::Ok(None))
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        unimplemented!()
    }

    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn cache_analysis(
        &self,
        _: StradaProjectAnalysis,
        _: &str,
        _: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn get_chat_history(
        &self,
        _: &str,
        _: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn store_note(
        &self,
        _: &JsString,
        _: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn store_error(
        &self,
        _: &AppError,
        _: StoreErrorContext,
        _: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn store_entry(&self, _: NewMemoryEntry) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn update_entry(
        &self,
        _: &str,
        _: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
        unimplemented!()
    }
    async fn retrieve_paginated(
        &self,
        _: RetrievalOptions,
        _: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unimplemented!()
    }
    async fn retrieve_semantic(
        &self,
        _: &JsString,
        _: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unimplemented!()
    }
    async fn retrieve_from_chat(
        &self,
        _: &str,
        _: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unimplemented!()
    }
    async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unimplemented!()
    }
    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        unimplemented!()
    }
    async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
        unimplemented!()
    }
    async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
}

/// A RAG pipeline that finds nothing.
struct Rag;

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
    async fn search(
        &self,
        _: &JsString,
        _: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        Ok(Vec::new())
    }
    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(js(""))
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
    async fn initialize(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        unimplemented!()
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
}

fn re_retrieval() -> ReRetrievalConfig {
    ReRetrievalConfig {
        enabled: true,
        interval: 2.0,
        topic_shift_enabled: false,
        topic_shift_threshold: 0.4,
        max_re_retrievals: 10.0,
        timeout_ms: 5000.0,
        memory_limit: 3.0,
        rag_top_k: 6.0,
    }
}

/// An orchestrator with a memory and, `refreshing`, the mid-run re-retrieval.
fn remembering(
    s: &Setup,
    memory: &Rc<Recall>,
    refreshing: bool,
    dir: &TempDir,
) -> Rc<Orchestrator> {
    s.orch(|o| {
        o.memory_db_path = Some(format!("{}/memory", dir.path()));
        o.memory_manager = Some(memory.clone());
        if refreshing {
            o.rag_pipeline = Some(Rc::new(Rag));
            o.re_retrieval_config = Some(re_retrieval());
        }
    })
}

/// The sessions' own manager: the transcript a turn leaves.
fn visible(orch: &Rc<Orchestrator>, chat: &str) -> usize {
    let sessions = orch.session_manager_for_tests();
    let session = sessions.get_or_create_session(chat).unwrap();
    sessions.get_visible_transcript(&session).len()
}

#[test]
fn persists_visible_transcript_after_each_turn() {
    run(async {
        let dir = TempDir::new().unwrap();
        let memory = Rc::new(Recall::default());
        let replies = [
            "First turn response.",
            "Second turn response.",
            "Third turn response.",
        ]
        .iter()
        .flat_map(|answer| [text_reply("Plan: respond."), text_reply(answer)])
        .collect();
        let s = setup(queued(replies, None));
        let orch = s.orch(|o| {
            o.require_confirmation = true;
            o.memory_db_path = Some(format!("{}/memory", dir.path()));
            o.memory_manager = Some(memory.clone());
        });
        for text in [
            "Hello, first message",
            "Follow-up message",
            "Another follow-up",
        ] {
            say(&orch, "multi-turn-1", "user1", text).await;
        }
        orch.dispose().await;
        assert!(!memory.stored.borrow().is_empty());
        assert!(visible(&orch, "multi-turn-1") >= 6);
    });
}

fn context(chat: &str, user: &str, project: &str) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        source_project_path: None,
        user_authorized_paths: None,
        working_directory: project.to_owned(),
        read_only: false,
        user_id: Some(user.to_owned()),
        recall_user_id: None,
        chat_id: Some(chat.to_owned()),
        session_id: None,
        channel: None,
        signal: None,
        parent_run: None,
        register_dynamic_tool: None,
        unregister_dynamic_tool: None,
        lookup_tool: None,
        on_skill_created: None,
        vault_registry: None,
        soul_loader: None,
        user_profile_store: None,
    }
}

async fn search(tool: &dyn ITool, query: &str, chat: &str, user: &str) -> String {
    let mut input = Object::new();
    input.insert("query", Value::from(query));
    tool.execute(input, context(chat, user, "/project"))
        .await
        .unwrap()
        .content
        .to_string_lossy()
}

async fn file_memory(dir: &TempDir) -> FileMemoryManager {
    let memory = FileMemoryManager::new(&format!("{}/db", dir.path()), None);
    memory.initialize().await.unwrap().unwrap();
    memory
}

#[test]
fn a_web_user_recalls_their_earlier_connections_conversation() {
    run(async {
        let dir = TempDir::new().unwrap();
        let memory_dir = TempDir::new().unwrap();
        let memory = file_memory(&dir).await;
        let s = setup(queued(
            vec![
                text_reply("Plan: acknowledge the level plan."),
                text_reply("Noted, a crane puzzle it is."),
                text_reply("Plan: acknowledge the level plan."),
                text_reply("Noted, a cart puzzle it is."),
            ],
            None,
        ));
        let shared: Rc<dyn IMemoryManager> = Rc::new(memory.clone());
        let orch = s.orch(|o| {
            o.require_confirmation = true;
            o.memory_db_path = Some(format!("{}/memory", memory_dir.path()));
            o.memory_manager = Some(shared.clone());
        });
        orch.handle_message(incoming(
            ChannelType::Web,
            "web-conn-1",
            Some("profile-alice"),
            "profile-alice",
            "Plan the harbour level with a tide timer",
        ))
        .await
        .unwrap();
        orch.handle_message(incoming(
            ChannelType::Slack,
            "C-team",
            Some("thread-9"),
            "U-alice",
            "Plan the orchard level with a harvest timer",
        ))
        .await
        .unwrap();
        orch.dispose().await;

        // The asserted words are not in the query: an empty result echoes the query.
        let tool = MemorySearchTool::new(shared);
        let next = search(
            &tool,
            "harbour level tide timer",
            "web-conn-2",
            "profile-alice",
        )
        .await;
        assert!(next.contains("crane puzzle"), "{next}");
        let someone = search(
            &tool,
            "harbour level tide timer",
            "web-conn-3",
            "profile-bob",
        )
        .await;
        assert!(!someone.contains("crane puzzle"), "{someone}");
        let same = search(&tool, "orchard level harvest timer", "C-team", "U-alice").await;
        assert!(same.contains("cart puzzle"), "{same}");
        let elsewhere = search(
            &tool,
            "orchard level harvest timer",
            "C-elsewhere",
            "U-alice",
        )
        .await;
        assert!(!elsewhere.contains("cart puzzle"), "{elsewhere}");
        memory.shutdown().await.unwrap().unwrap();
    });
}

/// `memory_search`, with the chat and answer of each run of it.
struct Spy {
    inner: MemorySearchTool,
    runs: RefCell<Vec<(Option<String>, String)>>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Spy {
    fn name(&self) -> String {
        self.inner.name()
    }
    fn description(&self) -> String {
        self.inner.description()
    }
    fn input_schema(&self) -> Object {
        self.inner.input_schema()
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let chat = context.chat_id.clone();
        let result = self.inner.execute(input, context).await?;
        self.runs
            .borrow_mut()
            .push((chat, result.content.to_string_lossy()));
        Ok(result)
    }
}

impl ITool for Spy {
    fn metadata(&self) -> Option<sb_contracts::agents::tools::tool_core_interface::ToolMetadata> {
        self.inner.metadata()
    }
}

#[test]
fn a_channel_messages_background_run_stores_a_web_users_conversation_as_theirs() {
    run(async {
        let dir = TempDir::new().unwrap();
        let memory_dir = TempDir::new().unwrap();
        let memory = file_memory(&dir).await;
        let shared: Rc<dyn IMemoryManager> = Rc::new(memory.clone());
        let tool = Rc::new(Spy {
            inner: MemorySearchTool::new(shared.clone()),
            runs: RefCell::default(),
        });
        let s = setup(failing("no script yet"));
        let orch = orch_with(
            &s.model,
            vec![s.tool.clone(), tool.clone()],
            &s.channel,
            &s.project.path(),
            |o| {
                o.memory_db_path = Some(format!("{}/memory", memory_dir.path()));
                o.memory_manager = Some(shared.clone());
            },
        );
        // What `BackgroundExecutor.runWorkerEnvelope("background")` hands the runner.
        let channel_task = |id: &str, prompt: &str, route: [&str; 4]| {
            let [chat, channel_type, conversation, user] = route;
            let mut request = request(prompt, chat);
            request.worker_mode = Some(WorkerRunMode::Background);
            request.task_run_id = Some(id.to_owned());
            request.channel_type = channel_type.to_owned();
            request.conversation_id = Some(conversation.to_owned());
            request.user_id = Some(user.to_owned());
            let orch = orch.clone();
            async move {
                work(&orch, request, &AbortController::new()).await;
            }
        };
        let script =
            |replies: Vec<_>| *s.model.chat.borrow_mut() = queued(replies, Some(approval()));
        let searching = || {
            calls_reply(
                "Let me check what we said before.",
                vec![call(
                    "tc-search",
                    "memory_search",
                    object(&[("query", "harbour level tide timer")]),
                )],
            )
        };
        let alice = |chat| [chat, "web", "profile-alice", "profile-alice"];

        script(vec![
            text_reply("Plan: acknowledge the level plan."),
            text_reply("Noted, a crane puzzle it is."),
        ]);
        channel_task(
            "task-a",
            "Plan the harbour level with a tide timer",
            alice("web-bg-1"),
        )
        .await;
        script(vec![
            text_reply("Plan: acknowledge the level plan."),
            text_reply("Noted, a cart puzzle it is."),
        ]);
        channel_task(
            "task-b",
            "Plan the orchard level with a harvest timer",
            ["C-bg-team", "slack", "thread-bg-9", "U-alice"],
        )
        .await;

        // Write side: the run's speaker owns the web conversation; a Slack thread stays its chat's.
        // `getChatHistory` has no caller in the port, so what the memory holds is read from the
        // `memory.json` it saves.
        // Shutting down saves what is pending; the same memory is opened again for the read side.
        memory.shutdown().await.unwrap().unwrap();
        memory.initialize().await.unwrap().unwrap();
        let saved = std::fs::read_to_string(format!("{}/db/memory.json", dir.path())).unwrap();
        let saved = sb_js::json::parse(&saved).unwrap();
        let owners = |chat: &str| {
            let text = |e: &Value, k: &str| {
                e.get(k)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
            };
            let entries = saved
                .as_array()
                .or_else(|| saved.get("entries").and_then(Value::as_array))
                .unwrap();
            entries
                .iter()
                .filter(|e| text(e, "chatId").as_deref() == Some(chat))
                .map(|e| text(e, "userId"))
                .collect::<Vec<_>>()
        };
        let web = owners("web-bg-1");
        assert!(!web.is_empty());
        assert!(
            web.iter().all(|u| u.as_deref() == Some("profile-alice")),
            "{web:?}"
        );
        let thread = owners("C-bg-team");
        assert!(!thread.is_empty());
        assert!(thread.iter().all(Option::is_none), "{thread:?}");

        // Read side, inside a run on the same route.
        script(vec![
            text_reply("Plan: look up the earlier level plan."),
            searching(),
            text_reply("Found it."),
        ]);
        channel_task(
            "task-c",
            "What did we decide for the harbour level?",
            alice("web-bg-2"),
        )
        .await;
        script(vec![
            text_reply("Plan: look up the earlier level plan."),
            searching(),
            text_reply("Nothing on record."),
        ]);
        channel_task(
            "task-d",
            "What did we decide for the harbour level?",
            ["web-bg-3", "web", "profile-bob", "profile-bob"],
        )
        .await;

        let runs = tool.runs.borrow().clone();
        let chats: Vec<_> = runs.iter().map(|(c, _)| c.as_deref()).collect();
        assert_eq!(chats, [Some("web-bg-2"), Some("web-bg-3")]);
        assert!(runs[0].1.contains("crane puzzle"), "{}", runs[0].1);
        assert!(!runs[1].1.contains("crane puzzle"), "{}", runs[1].1);

        // The thread's conversation does not follow Alice into another chat.
        let elsewhere = search(
            tool.as_ref(),
            "orchard level harvest timer",
            "C-bg-elsewhere",
            "U-alice",
        )
        .await;
        assert!(!elsewhere.contains("cart puzzle"), "{elsewhere}");
        let same = search(
            tool.as_ref(),
            "orchard level harvest timer",
            "C-bg-team",
            "U-alice",
        )
        .await;
        assert!(same.contains("cart puzzle"), "{same}");
        orch.dispose().await;
        memory.shutdown().await.unwrap().unwrap();
    });
}

#[test]
fn a_disposed_orchestrator_has_finished_writing_the_session_file_of_its_last_run() {
    run(async {
        let dir = TempDir::new().unwrap();
        let s = setup(queued(
            vec![text_reply("Plan: answer."), text_reply("Answered.")],
            None,
        ));
        let memory = Rc::new(Recall::default());
        let orch = s.orch(|o| {
            o.require_confirmation = true;
            o.memory_db_path = Some(dir.path().to_owned());
            o.memory_manager = Some(memory);
        });
        say(&orch, "dispose-flush-1", "user1", "Answer me").await;
        orch.dispose().await;
        let files: Vec<String> = std::fs::read_dir(format!("{}/sessions", dir.path()))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, ["dispose-flush-1.json"]);
    });
}

#[test]
fn carries_agent_state_across_turns_within_same_session() {
    run(async {
        let s = setup(queued(
            vec![
                text_reply("Plan: acknowledge the castle module request."),
                text_reply("I understand you want to build a castle module."),
                text_reply("Plan: add towers."),
                text_reply("Adding towers to the castle module."),
            ],
            None,
        ));
        let orch = s.orch(|o| o.require_confirmation = true);
        say(
            &orch,
            "state-carry-1",
            "user1",
            "I want to build a castle module",
        )
        .await;
        say(&orch, "state-carry-1", "user1", "Now add towers to it").await;
        let asked = s.model.asked.borrow();
        let last = &asked.last().unwrap().messages;
        assert!(last.len() >= 3);
        assert!(json_all(last).contains("castle module"));
    });
}

#[test]
fn accumulates_visible_messages_correctly_across_handle_message_calls() {
    run(async {
        let replies = ["Response A", "Response B", "Response C"]
            .iter()
            .flat_map(|answer| [text_reply("Plan: answer."), text_reply(answer)])
            .collect();
        let s = setup(queued(replies, None));
        let orch = s.orch(|o| o.require_confirmation = true);
        for i in 1..=3 {
            say(&orch, "accumulate-1", "user1", &format!("Message {i}")).await;
        }
        assert_eq!(
            *s.channel.markdown.borrow(),
            ["Response A", "Response B", "Response C"]
                .map(|r| ("accumulate-1".to_owned(), r.to_owned()))
        );
    });
}

#[test]
fn interaction_policy_blocks_background_task_when_explicit_plan_review_is_required() {
    run(async {
        let draft = text_reply(
            "## Plan\n1. Read files\n2. Analyze patterns\n3. Generate report\n\nfile_read Assets/Scripts/main.cs\nfile_read Assets/Scripts/helper.cs",
        );
        let s = setup(queued(vec![draft.clone(), draft], None));
        let orch = s.orch(|_| {});
        let (result, _) = work(
            &orch,
            request(
                "Show me the plan before you touch the code.",
                "bg-plan-review-block-1",
            ),
            &abort(),
        )
        .await;
        assert!(!result.final_text.is_empty());
        assert_eq!(s.model.calls(), 2);
        assert_eq!(s.tool.run_count(), 0);
        orch.dispose().await;
    });
}

/// Plan, three tool turns, the closing text, and then `after`.
fn three_reads(
    plan: &str,
    closing: &str,
    after: Option<sb_contracts::agents::providers::provider_core_interface::ProviderResponse>,
) -> Script {
    queued(
        vec![
            text_reply(plan),
            tool_reply("Step 1: read", "file_read"),
            tool_reply("Step 2: read more", "file_read"),
            tool_reply("Step 3: analyze", "file_read"),
            text_reply(closing),
        ],
        after,
    )
}

#[test]
fn refreshes_memory_context_after_tool_execution_modifies_files_interactive() {
    run(async {
        let dir = TempDir::new().unwrap();
        let memory = Recall::new("initial memory", "initial memory");
        let s = setup(three_reads(
            "Plan: analyze files",
            "Analysis complete.",
            None,
        ));
        let orch = remembering(&s, &memory, true, &dir);
        say(
            &orch,
            "rr-integration-1",
            "user1",
            "Analyze files and update memory",
        )
        .await;
        assert!(memory.retrieved.get() > 1, "{}", memory.retrieved.get());
        orch.dispose().await;
    });
}

#[test]
fn refreshes_memory_context_in_background_task_loop() {
    run(async {
        let dir = TempDir::new().unwrap();
        let memory = Recall::new("initial context", "refreshed context after tool run");
        let s = setup(three_reads(
            "Plan: analyze with memory refresh",
            "All steps completed.\n**DONE**",
            Some(approval()),
        ));
        let orch = remembering(&s, &memory, true, &dir);
        let (result, _) = work(
            &orch,
            request("Analyze with memory refresh", "rr-bg-integration-1"),
            &abort(),
        )
        .await;
        assert!(memory.retrieved.get() > 1);
        // The second retrieval returns the refreshed context.
        let MemoryResult::Ok(second) = memory
            .retrieve(RetrievalOptions {
                base: BaseRetrievalOptions::default(),
                mode: RetrievalMode::Text(TextMode {
                    query: js("x"),
                    use_tf_idf: None,
                }),
            })
            .await
            .unwrap()
        else {
            panic!("retrieval failed");
        };
        assert_eq!(
            second[0].entry.base.content,
            js("refreshed context after tool run")
        );
        assert!(!result.final_text.is_empty());
        orch.dispose().await;
    });
}

fn workers(asked: &[Asked]) -> Vec<&Asked> {
    asked
        .iter()
        .filter(|a| {
            a.messages
                .last()
                .is_some_and(|m| json_of(m).contains("Current worker role:"))
        })
        .collect()
}

fn holds(messages: &[ConversationMessage], text: &str) -> bool {
    json_all(messages).contains(text)
}

#[test]
fn puts_what_a_mid_run_refresh_recalled_into_the_history_and_leaves_the_system_prompt() {
    run(async {
        const RECALLED: &str = "refreshed context after tool run";
        let dir = TempDir::new().unwrap();
        let memory = Recall::new("initial context", RECALLED);
        let s = setup(three_reads(
            "Plan: analyze with memory refresh",
            "All steps completed.\n**DONE**",
            Some(approval()),
        ));
        let orch = remembering(&s, &memory, true, &dir);
        work(
            &orch,
            request("Analyze with memory refresh", "rr-bg-history-1"),
            &abort(),
        )
        .await;
        {
            let asked = s.model.asked.borrow();
            let calls = workers(&asked);
            let first = calls
                .iter()
                .position(|a| holds(&a.messages, RECALLED))
                .expect("no worker call carried the recall");
            assert!(calls.iter().all(|a| !a.system.contains(RECALLED)));
            let prompts: std::collections::HashSet<_> = calls.iter().map(|a| &a.system).collect();
            assert_eq!(prompts.len(), 1);
            assert!(calls.len() > first + 1);
            let recall_turn = calls[first]
                .messages
                .iter()
                .position(|m| {
                    matches!(m, ConversationMessage::User(_)) && json_of(m).contains(RECALLED)
                })
                .unwrap();
            assert!(
                json_of(&calls[first].messages[recall_turn])
                    .contains("## Recalled during this task")
            );
            for later in &calls[first + 1..] {
                assert!(json_of(&later.messages[recall_turn]).contains(RECALLED));
            }
        }
        orch.dispose().await;
    });
}

#[test]
fn keeps_a_mid_run_recall_in_every_later_call_of_a_long_run_through_the_message_cap_trims() {
    run(async {
        const RECALLED: &str = "RECALLED-ITEM-42: the build reads its settings from a sidecar file";
        const TOOL_STEPS: u32 = 64;
        let dir = TempDir::new().unwrap();
        let memory = Recall::new("initial context", RECALLED);
        let (mut calls, mut steps) = (0, 0);
        let s = setup(Box::new(move |_| {
            calls += 1;
            Some(Ok(if calls == 1 {
                text_reply("Plan: read every file in turn")
            } else if steps < TOOL_STEPS {
                steps += 1;
                calls_reply(
                    &format!("Reading file {steps}"),
                    vec![call(
                        &format!("tc-long-{steps}"),
                        "file_read",
                        object(&[("path", &format!("src/file-{steps}.cs"))]),
                    )],
                )
            } else if steps == TOOL_STEPS {
                steps += 1;
                text_reply("All files read.\n**DONE**")
            } else {
                approval()
            }))
        }));
        let orch = s.orch(|o| {
            o.memory_db_path = Some(format!("{}/memory", dir.path()));
            o.memory_manager = Some(memory.clone());
            o.rag_pipeline = Some(Rc::new(Rag));
            o.re_retrieval_config = Some(re_retrieval());
            let mut task = DEFAULT_TASK_CONFIG.clone();
            task.background_epoch_max_iterations = 200.0;
            o.task_config = Some(task);
        });
        work(
            &orch,
            request("Read every file of the project", "rr-bg-long-trim-1"),
            &abort(),
        )
        .await;
        {
            let asked = s.model.asked.borrow();
            let calls = workers(&asked);
            assert!(s.tool.run_count() >= 60);
            let first = calls
                .iter()
                .position(|a| holds(&a.messages, RECALLED))
                .expect("no worker call carried the recall");
            let later = &calls[first + 1..];
            // The run went on long enough for the cap to trim the turn that first carried the recall.
            let first_turn = calls[first]
                .messages
                .iter()
                .map(json_of)
                .find(|m| m.contains(RECALLED))
                .unwrap();
            assert!(
                later
                    .iter()
                    .any(|a| a.messages.iter().all(|m| json_of(m) != first_turn))
            );
            assert!(later.iter().map(|a| a.messages.len()).max().unwrap() <= 81);
            assert!(later.len() >= 55, "{}", later.len());
            for a in later {
                assert!(holds(&a.messages, RECALLED));
            }
            // The trimmed turns reached memory, the recall did not.
            let stored = memory.stored.borrow();
            assert!(stored.iter().any(|(t, _, _)| t.contains("Reading file 1")));
            for (transcript, user, assistant) in stored.iter() {
                assert!(!transcript.contains(RECALLED));
                assert!(!user.contains(RECALLED));
                assert!(!assistant.contains(RECALLED));
            }
        }
        orch.dispose().await;
    });
}

#[test]
fn does_not_trigger_re_retrieval_when_config_is_disabled() {
    run(async {
        let dir = TempDir::new().unwrap();
        let memory = Recall::new("only memory", "only memory");
        let s = setup(queued(
            vec![
                text_reply("Plan: do the analysis"),
                tool_reply("Step 1", "file_read"),
                tool_reply("Step 2", "file_read"),
                tool_reply("Step 3", "file_read"),
                text_reply("Done."),
            ],
            None,
        ));
        let orch = remembering(&s, &memory, false, &dir);
        say(
            &orch,
            "rr-disabled-1",
            "user1",
            "Do analysis without re-retrieval",
        )
        .await;
        assert!(memory.retrieved.get() <= 1);
        orch.dispose().await;
    });
}
