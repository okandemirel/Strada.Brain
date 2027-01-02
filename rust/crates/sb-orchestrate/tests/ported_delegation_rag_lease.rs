//! `src/tests/integration/delegation-rag-lease.test.ts`: a delegated run in a workspace lease, with
//! the root's code context. The real manager, orchestrator, runner and lease manager (temp copy),
//! the real `file_read` / `file_write` / `code_search` tools. The model is scripted behind `Fetch`.
//!
//! One stand-in: the retrieval crate is no dependency of this one, so the indexed pipeline is
//! [`Index`]. As the original's, it is built from the real checkout: every chunk carries that
//! checkout's absolute path.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::WorkerToolMetadata;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationMode, DelegationRequest, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::rag::traits::{IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{
    BaseChunk, ChunkBody, ChunkKind, CodeFields, ContextBudget, IndexingStats, SearchOptions,
    SearchResult,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, LeaseSource, orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Emit, Task};
use sb_security::security::browser_security::FetchBody;
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::file_read::FileReadTool;
use sb_tools::agents::tools::file_write::FileWriteTool;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceCommandRunner, WorkspaceLeaseManager, WorkspaceLeaseManagerOptions,
};

fn s(text: &str) -> Value {
    Value::String(JsString::from(text))
}

fn obj(entries: Vec<(&str, Value)>) -> Object {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    object
}

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|t| t.to_string_lossy())
        .unwrap_or_default()
}

/// The real path, for comparing folders (`/var` is a link on macOS).
fn real(path: impl AsRef<Path>) -> PathBuf {
    std::fs::canonicalize(path).unwrap()
}

// An invented project: an orchard with bee hives.
const RULES_REL: &str = "Assets/Scripts/Hives/HiveRules.cs";
const NOTES_REL: &str = "Docs/HiveNotes.md";
const PRESS_REL: &str = "Assets/Scripts/Production/HoneyPress.cs";
const RULES: &str = "namespace Orchard.Hives
{
    public static class HiveRules
    {
        // How many hives one plot may hold at once.
        public const int MaxHivesPerPlot = 5;
    }
}
";
const PRESS: &str = "namespace Orchard.Production
{
    public sealed class HoneyPress
    {
        // Units of nectar that make one jar of honey.
        public const float NectarPerJar = 3.5f;
    }
}
";
const PROMPT: &str =
    "How many hives may a single plot hold? Write the answer into Docs/HiveNotes.md.";
/// Written into the lease's copy only, so a read that shows it was served from the lease.
const LEASE_MARK: &str = "// LEASE COPY";

// ─── the indexed pipeline ────────────────────────────────────────────────────

/// One dimension per domain word, so the prompt lands on the hive file.
fn embed(text: &str) -> Vec<f64> {
    let lower = text.to_lowercase();
    ["hive", "plot", "nectar", "honey", "jar"]
        .iter()
        .map(|word| lower.matches(word).count() as f64)
        .chain([0.1])
        .collect()
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f64>();
    dot(a, b) / (dot(a, a).sqrt() * dot(b, b).sqrt())
}

/// One class chunk per file of the checkout it was built from.
struct Index(Vec<(String, &'static str, &'static str)>);

impl Index {
    fn of(project: &str) -> Self {
        Index(vec![
            (format!("{project}/{RULES_REL}"), "HiveRules", RULES),
            (format!("{project}/{PRESS_REL}"), "HoneyPress", PRESS),
        ])
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Index {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        self.get_stats()
    }
    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let options = options.unwrap_or_default();
        let query = embed(&query.to_string_lossy());
        let mut found: Vec<SearchResult> = self
            .0
            .iter()
            .map(|(path, symbol, content)| {
                let score = cosine(&query, &embed(content));
                SearchResult {
                    chunk: sb_contracts::rag::types::Chunk {
                        base: BaseChunk {
                            id: path.clone(),
                            content: JsString::from(*content),
                            content_hash: (*symbol).to_owned(),
                            file_content_hash: None,
                            file_path: path.clone(),
                            indexed_at: 0.0,
                            embedding: None,
                            read_from: Object::new(),
                        },
                        body: ChunkBody::Code(CodeFields {
                            kind: ChunkKind::from("class"),
                            start_line: 1.0,
                            end_line: content.lines().count() as f64,
                            symbol: Some(JsString::from(*symbol)),
                            parent_symbol: None,
                            namespace: None,
                            language: "csharp".to_owned(),
                            access_modifier: None,
                            type_parameters: None,
                        }),
                    },
                    vector_score: score,
                    rerank_score: None,
                    final_score: score,
                    matched_keywords: None,
                    match_explanation: None,
                }
            })
            .filter(|r| r.final_score >= options.min_score.unwrap_or(0.0))
            .collect();
        found.sort_by(|a, b| b.final_score.total_cmp(&a.final_score));
        found.truncate(options.top_k.map_or(usize::MAX, |k| k as usize));
        Ok(found)
    }
    /// The heading of the original's formatter, over the paths it is handed.
    fn format_context(
        &self,
        results: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        let sections: Vec<String> = results
            .iter()
            .map(|r| {
                let ChunkBody::Code(code) = &r.chunk.body else {
                    return String::new();
                };
                format!(
                    "### class · {} ({}:{}-{}) [score: {:.3}]\n```csharp\n{}\n```",
                    code.symbol.as_ref().unwrap().to_string_lossy(),
                    r.chunk.base.file_path,
                    code.start_line,
                    code.end_line,
                    r.final_score,
                    r.chunk.base.content.to_string_lossy()
                )
            })
            .collect();
        Ok(JsString::from(sections.join("\n\n").as_str()))
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        Ok(IndexingStats {
            total_files: self.0.len() as f64,
            total_chunks: self.0.len() as f64,
            indexed_at: 0.0,
            duration_ms: 0.0,
            changed_files: 0.0,
            errors: Vec::new(),
        })
    }
}

// ─── the scripted model ──────────────────────────────────────────────────────

struct ToolCall {
    name: String,
    run_root: String,
    content: String,
    is_error: bool,
    /// `file_write` only: whether the file is in (the checkout, the run's root) right after it.
    landed: Option<(bool, bool)>,
}

type Step = Box<dyn Fn(&str) -> (&'static str, Object)>;

#[derive(Default)]
struct Script {
    /// The system prompt of each worker call.
    systems: RefCell<Vec<String>>,
    calls: RefCell<Vec<ToolCall>>,
    plan: Vec<Step>,
}

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let chunk: Task<Result<Option<Vec<u8>>, Thrown>> = Task::pending();
        chunk.settle(Ok(self.0.borrow_mut().take()));
        chunk
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done: Task<Result<(), Thrown>> = Task::pending();
        done.settle(Ok(()));
        done
    }
}

struct Model(Rc<Script>);

impl Fetch for Model {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(FetchBody::Text(body)) => parse(body).unwrap(),
            Some(FetchBody::Bytes(body)) => parse(&String::from_utf8_lossy(body)).unwrap(),
            None => Value::Object(Object::new()),
        };
        let has_tools = body
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|t| !t.is_empty());
        let mut message = obj(vec![("role", s("assistant"))]);
        let mut finish = "stop";
        if has_tools {
            let system: String = body
                .get("messages")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .filter(|m| text_of(m, "role") == "system")
                .map(|m| text_of(m, "content"))
                .collect();
            self.0.systems.borrow_mut().push(system);
            let done = self.0.calls.borrow().len();
            if let Some(step) = self.0.plan.get(done) {
                let shown = self.0.systems.borrow()[0].clone();
                let (name, input) = step(&shown);
                let function = obj(vec![
                    ("name", s(name)),
                    ("arguments", s(&stringify(&Value::Object(input)).unwrap())),
                ]);
                let call = obj(vec![
                    ("id", s(&format!("tc-{done}"))),
                    ("type", s("function")),
                    ("function", Value::Object(function)),
                ]);
                message.insert("content", s(""));
                message.insert("tool_calls", Value::Array(vec![Value::Object(call)]));
                finish = "tool_calls";
            } else {
                message.insert("content", s("Done: the hive notes are written."));
            }
        } else {
            message.insert("content", s("OK"));
        }
        let choice = obj(vec![
            ("message", Value::Object(message)),
            ("finish_reason", s(finish)),
        ]);
        let usage = obj(vec![
            ("prompt_tokens", Value::Number(100.0)),
            ("completion_tokens", Value::Number(20.0)),
            ("total_tokens", Value::Number(120.0)),
        ]);
        let reply = stringify(&Value::Object(obj(vec![
            ("choices", Value::Array(vec![Value::Object(choice)])),
            ("usage", Value::Object(usage)),
        ])))
        .unwrap();
        let done: Task<Result<Response, Thrown>> = Task::pending();
        done.settle(Ok(Response::new(
            200.0,
            Headers::from_init(&[("content-type".to_owned(), "application/json".to_owned())])
                .unwrap(),
            Some(Rc::new(Once(RefCell::new(Some(reply.into_bytes()))))),
        )));
        done
    }
}

// ─── the recorded tools ──────────────────────────────────────────────────────

/// A tool whose calls are recorded with the run's root; a write also records where its file
/// landed.
struct Recorded {
    inner: Rc<dyn ITool>,
    project: String,
    script: Rc<Script>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Recorded {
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
        let name = self.inner.name();
        let run_root = context.project_path.clone();
        if name == "file_read" && real(&run_root) != real(&self.project) {
            // The lease is a copy seeded before the run: mark the copy, so a read says which file
            // it opened.
            std::fs::write(
                Path::new(&run_root).join(RULES_REL),
                format!("{RULES}{LEASE_MARK}\n"),
            )
            .unwrap();
        }
        let result = self.inner.execute(input, context).await?;
        let landed = (name == "file_write").then(|| {
            (
                Path::new(&self.project).join(NOTES_REL).exists(),
                Path::new(&run_root).join(NOTES_REL).exists(),
            )
        });
        self.script.calls.borrow_mut().push(ToolCall {
            name,
            // The lease is gone after the run: the real path is taken while it stands.
            run_root: real(&run_root).to_string_lossy().into_owned(),
            content: result.content.to_string_lossy(),
            is_error: result.is_error == Some(true),
            landed,
        });
        Ok(result)
    }
}

impl ITool for Recorded {
    fn metadata(&self) -> Option<ToolMetadata> {
        self.inner.metadata()
    }
    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        self.inner.get_metadata()
    }
    fn read_only_undeclared(&self) -> bool {
        self.inner.read_only_undeclared()
    }
    fn is_plugin(&self) -> Option<bool> {
        self.inner.is_plugin()
    }
}

struct NoEvents;

impl Emit<LearningEvent> for NoEvents {
    fn emit(&self, _: &LearningEvent) {}
}

// ─── one delegation ──────────────────────────────────────────────────────────

struct Fixture {
    tmp: tempfile::TempDir,
    project: String,
    lease_root: String,
}

fn fixture() -> Fixture {
    let tmp = tempfile::TempDir::new().unwrap();
    let base = tmp.path().to_string_lossy().into_owned();
    let project = format!("{base}/orchard");
    let lease_root = format!("{base}/leases");
    std::fs::create_dir(&lease_root).unwrap();
    for (rel, body) in [(RULES_REL, RULES), (PRESS_REL, PRESS)] {
        let file = Path::new(&project).join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, body).unwrap();
    }
    Fixture {
        tmp,
        project,
        lease_root,
    }
}

async fn delegate(fx: &Fixture, script: Rc<Script>, with_lease: bool) {
    let scratch = fx.tmp.path().to_string_lossy().into_owned();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), format!("{scratch}/daemon.db"))
            .with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    tracker.initialize().unwrap();
    let handle = storage.get_database().unwrap();
    let log = DelegationLog::new(db.clone(), handle.clone()).unwrap();

    let rag: Rc<dyn IRAGPipeline> = Rc::new(Index::of(&fx.project));
    let tools: Vec<(Rc<dyn ITool>, bool)> = vec![
        (Rc::new(FileReadTool), true),
        (Rc::new(FileWriteTool), false),
        (Rc::new(CodeSearchTool::new(rag.clone())), true),
    ];
    let metadata: LinkedHashMap<String, WorkerToolMetadata> = tools
        .iter()
        .map(|(tool, read_only)| {
            (
                tool.name(),
                WorkerToolMetadata {
                    read_only: Some(*read_only),
                    ..WorkerToolMetadata::default()
                },
            )
        })
        .collect();
    let parent_tools = tools
        .into_iter()
        .map(|(inner, _)| {
            Rc::new(Recorded {
                inner,
                project: fx.project.clone(),
                script: script.clone(),
            }) as Rc<dyn ITool>
        })
        .collect();

    // A temp copy runs no command. One that did would run git under this process's `GIT_*`.
    let commands: Rc<RefCell<Vec<String>>> = Rc::default();
    let runner: WorkspaceCommandRunner = {
        let commands = commands.clone();
        Rc::new(move |params| {
            commands.borrow_mut().push(params.command);
            let refused: LocalFuture<'static, _> =
                Box::pin(async { Err(AppError::new("no command runs in this test")) });
            refused
        })
    };
    let leases = with_lease.then(|| {
        Rc::new(
            WorkspaceLeaseManager::new_in(
                WorkspaceLeaseManagerOptions {
                    project_root: fx.project.clone(),
                    lease_root: Some(fx.lease_root.clone()),
                    prefer_git_worktree: Some(false),
                    command_runner: Some(runner),
                    worktree_timeout_ms: None,
                    submodule_timeout_ms: None,
                    additional_excludes: None,
                    project_lock_timeout_ms: None,
                    code_index: None,
                },
                &|name| {
                    (!name.starts_with("GIT_"))
                        .then(|| std::env::var(name).ok())
                        .flatten()
                },
            )
            .unwrap(),
        ) as Rc<dyn LeaseSource>
    });

    let tiers: Vec<(ModelTier, String)> = [
        ModelTier::Local,
        ModelTier::Cheap,
        ModelTier::Standard,
        ModelTier::Premium,
    ]
    .into_iter()
    .map(|tier| (tier, "opencode:scripted".to_owned()))
    .collect();
    let env = Env::from(sb_replay::tool_failure_env());
    let manager = DelegationManager::new(DelegationManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: DelegationConfig {
            enabled: true,
            max_depth: 2.0,
            max_concurrent_per_parent: 3.0,
            tiers: tiers.clone(),
            types: vec![DelegationTypeConfig {
                name: "code_review".to_owned(),
                tier: ModelTier::Cheap,
                timeout_ms: 60_000.0,
                max_iterations: 8.0,
                system_prompt: None,
            }],
            verbosity: DelegationVerbosity::Quiet,
        },
        tier_router: Rc::new(TierRouter::new(&tiers, Some((db.clone(), handle))).unwrap()),
        delegation_log: log,
        event_bus: Rc::new(NoEvents),
        budget_tracker: tracker,
        project_path: fx.project.clone(),
        read_only: false,
        default_language: None,
        stream_initial_timeout_ms: None,
        stream_stall_timeout_ms: None,
        streaming_enabled: Some(false),
        strada_deps: StradaDepsStatus::default(),
        strada_config: None,
        parent_tools,
        tool_metadata_by_name: Rc::new(RefCell::new(metadata)),
        // Bootstrap's shared deps with every optional hook off.
        shared_orchestrator_deps: SharedOrchestratorDeps {
            event_emitter: Some(Rc::new(NoEvents)),
            autonomous_default_enabled: Some(false),
            autonomous_default_hours: Some(24.0),
            conformance_enabled: Some(false),
            progress_assessment_enabled: Some(false),
            ..SharedOrchestratorDeps::default()
        },
        api_keys: HashMap::from([("opencode".to_owned(), ["script", "ed"].concat())]),
        provider_credentials: None,
        provider_base_urls: None,
        provider_models: None,
        provider_response_timeout_ms: None,
        preferences_db_path: Some(format!("{scratch}/prefs")),
        verified_local_providers: Vec::new(),
        provider_chain: Vec::new(),
        chain_is_exhaustive: false,
        workspace_lease_manager: leases,
        provider_router: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        rag_pipeline: Some(rag),
        model_intelligence: None,
        get_agent_budget_cap: None,
        env: env.clone(),
        provider_deps: ProviderDeps {
            http: Rc::new(Model(script)),
            env: env.clone(),
            spawn_sync: ProviderDeps::default().spawn_sync,
        },
        provider_db: db,
        provider_health: ProviderHealthRegistry::new(Default::default(), env),
        create_orchestrator: orchestrator_factory(),
    });
    let result = manager
        .delegate(DelegationRequest {
            r#type: "code_review".to_owned(),
            task: JsString::from(PROMPT),
            context: None,
            parent_agent_id: "parent-001".to_owned(),
            depth: 0.0,
            mode: DelegationMode::Sync,
            tool_context: ToolContext::default(),
            budget_slice: None,
        })
        .await;
    manager.shutdown(None).await.unwrap();
    result.unwrap();
    assert_eq!(*commands.borrow(), Vec::<String>::new());
}

/// Runs one delegation of the given plan and hands what it recorded to `check`.
fn delegated(
    with_lease: bool,
    plan: impl FnOnce(&str) -> Vec<Step> + 'static,
    check: impl FnOnce(&Fixture, &[String], &[ToolCall]) + 'static,
) {
    static LOGGER: std::sync::Once = std::sync::Once::new();
    LOGGER.call_once(|| {
        let file = std::env::temp_dir().join(format!("rag-lease-{}.log", std::process::id()));
        sb_log::logger::create_logger("error", &file.to_string_lossy()).unwrap();
    });
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let fx = fixture();
        let script = Rc::new(Script {
            plan: plan(&fx.project),
            ..Script::default()
        });
        delegate(&fx, script.clone(), with_lease).await;
        check(&fx, &script.systems.borrow(), &script.calls.borrow());
    })
    .unwrap();
}

/// The location the code context gives for `HiveRules.cs`: `(<path>:<start>-<end>)`.
fn shown_rules_path(system: &str) -> String {
    system
        .split('(')
        .skip(1)
        .filter_map(|part| part.split_once(')').map(|(inside, _)| inside))
        .filter(|inside| !inside.contains('\n'))
        .find_map(|inside| {
            let (path, lines) = inside.rsplit_once(':')?;
            let (start, end) = lines.split_once('-')?;
            (path.ends_with("HiveRules.cs")
                && start.parse::<u32>().is_ok()
                && end.parse::<u32>().is_ok())
            .then(|| path.to_owned())
        })
        .expect("the code context does not name HiveRules.cs")
}

fn input(entries: Vec<(&str, &str)>) -> Object {
    obj(entries.into_iter().map(|(k, v)| (k, s(v))).collect())
}

fn read_shown_then_search() -> Vec<Step> {
    vec![
        Box::new(|system| {
            (
                "file_read",
                input(vec![("path", &shown_rules_path(system))]),
            )
        }),
        Box::new(|_| ("code_search", input(vec![("query", "hive plot")]))),
    ]
}

// describe: a delegated run in a workspace lease, with the root's code context

#[test]
fn measured_the_checkout_s_absolute_path_given_to_file_read_and_file_write_in_a_lease_opens_the_lease_s_copy()
 {
    delegated(
        true,
        |project| {
            let rules = format!("{project}/{RULES_REL}");
            let notes = format!("{project}/{NOTES_REL}");
            vec![
                Box::new(move |_| ("file_read", input(vec![("path", &rules)]))),
                Box::new(move |_| {
                    (
                        "file_write",
                        input(vec![
                            ("path", &notes),
                            ("content", "A plot holds 5 hives.\n"),
                        ]),
                    )
                }),
            ]
        },
        |fx, _, calls| {
            let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, ["file_read", "file_write"]);
            let (read, write) = (&calls[0], &calls[1]);
            // The run is rooted in its lease, not in the checkout.
            assert_eq!(
                Path::new(&read.run_root).parent().unwrap(),
                real(&fx.lease_root)
            );
            // Not refused, and served from the lease's copy.
            assert!(!read.is_error, "{}", read.content);
            assert!(read.content.contains(LEASE_MARK), "{}", read.content);
            // Not refused, and written into the lease: the checkout has nothing until the lease
            // publishes.
            assert!(!write.is_error, "{}", write.content);
            assert_eq!(write.landed, Some((false, true)));
        },
    );
}

#[test]
fn in_a_lease_the_code_context_and_code_search_name_the_file_relative_to_the_run_s_root_and_that_path_opens_the_lease_s_copy()
 {
    delegated(
        true,
        |_| read_shown_then_search(),
        |fx, systems, calls| {
            assert_eq!(shown_rules_path(&systems[0]), RULES_REL);
            let (read, search) = (&calls[0], &calls[1]);
            assert_eq!(
                Path::new(&read.run_root).parent().unwrap(),
                real(&fx.lease_root)
            );
            assert!(!read.is_error, "{}", read.content);
            assert!(read.content.contains(LEASE_MARK), "{}", read.content);
            assert!(
                search
                    .content
                    .contains(&format!("### [CLASS] {RULES_REL}:L")),
                "{}",
                search.content
            );
            assert!(!search.content.contains(&fx.project), "{}", search.content);
            let real_project = real(&fx.project).to_string_lossy().into_owned();
            assert!(
                !search.content.contains(&real_project),
                "{}",
                search.content
            );
        },
    );
}

#[test]
fn a_run_rooted_in_the_checkout_no_lease_is_shown_the_checkout_s_absolute_paths_as_before() {
    delegated(
        false,
        |_| read_shown_then_search(),
        |fx, systems, calls| {
            let indexed = format!("{}/{RULES_REL}", fx.project);
            assert_eq!(shown_rules_path(&systems[0]), indexed);
            let (read, search) = (&calls[0], &calls[1]);
            assert_eq!(Path::new(&read.run_root), real(&fx.project));
            assert!(!read.is_error, "{}", read.content);
            assert!(
                read.content.contains("MaxHivesPerPlot = 5"),
                "{}",
                read.content
            );
            assert!(
                search.content.contains(&format!("### [CLASS] {indexed}:L")),
                "{}",
                search.content
            );
        },
    );
}
