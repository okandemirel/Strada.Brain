//! The system prompt and the trajectory replay, against stand-in collaborators.

use std::cell::RefCell;
use std::collections::HashMap;

use hashlink::LinkedHashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, PhaseOutcomeTelemetry, PhaseVerdict, TaskClassification, TaskComplexity,
    TaskCriticality, TaskType, VerifierDecision,
};
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::learning::types::{
    RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactMatch, RuntimeArtifactState,
    RuntimeArtifactStats, TrajectoryPhaseReplay, TrajectoryReplayContext,
};
use sb_contracts::rag::traits::{IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{
    BaseChunk, Chunk, ChunkBody, ContextBudget, FormattedContext, GenericFields, IndexingStats,
    SearchOptions, SearchResult,
};
use sb_contracts::skills::types::{SkillEntry, SkillInject, SkillManifest, SkillStatus, SkillTier};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::agents::trajectory_replay_retriever::{
    InsightsParams, TaskRunReplayContextResult, TrajectoryReplayInsightResult,
};
use sb_learning::learning::runtime_artifact_manager::{MatchForTaskParams, RuntimeArtifactMatches};
use sb_memory::memory::unified::task_execution_store::TaskExecutionMemory;
use sb_prompt::PromptError;
use sb_prompt::agents::orchestrator_context_builder as cb;
use sb_prompt::agents::orchestrator_text_utils::{IdentityLinkResolver, ProfileView};
use sb_prompt::agents::orchestrator_trajectory_replay as tr;

use super::*;

/// A union's member from its text.
fn named<T>(parse: fn(&str) -> Option<T>, text: &str) -> T {
    parse(text).unwrap_or_else(|| panic!("no member {text}"))
}

fn task_memory(value: &Value) -> TaskExecutionMemory {
    let list_or_empty = |key: &str| match value.get(key) {
        Some(v) => v.clone(),
        None => Value::Array(Vec::new()),
    };
    TaskExecutionMemory {
        scope_key: "who".to_owned(),
        topics: Value::Array(Vec::new()),
        session_summary: opt_text(at(value, "sessionSummary")),
        open_items: list_or_empty("openItems"),
        branch_summary: opt_text(at(value, "branchSummary")),
        verifier_summary: opt_text(at(value, "verifierSummary")),
        learned_insights: list_or_empty("learnedInsights"),
        updated_at: 0.0,
    }
}

struct Store {
    spec: Value,
    calls: Calls,
}

impl cb::TaskExecutionReader for Store {
    fn get_memory(&self, scope: &str) -> Result<Option<TaskExecutionMemory>, PromptError> {
        note(&self.calls, vec!["getMemory".into(), scope.into()]);
        if text_of(&self.spec) == "throws" {
            return Err(PromptError::Thrown("database is locked".to_owned()));
        }
        Ok(Some(task_memory(&self.spec)))
    }
}

struct Rag {
    spec: Value,
    calls: Calls,
}

fn budget_value(budget: Option<&ContextBudget>) -> Value {
    budget.map_or(Value::Null, |b| {
        object([
            ("maxTokens", b.max_tokens.into()),
            ("truncationStrategy", "drop_lowest".into()),
            ("contextLines", b.context_lines.into()),
        ])
    })
}

impl Rag {
    fn format(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        note(
            &self.calls,
            vec![
                "format".into(),
                (results.len() as f64).into(),
                budget_value(budget),
            ],
        );
        if text_of(at(&self.spec, "fails")) == "format" {
            return Err(AppError::new("format down"));
        }
        Ok(js(at(&self.spec, "text")))
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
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

    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        let options = options.unwrap();
        note(
            &self.calls,
            vec![
                "search".into(),
                query.clone().into(),
                object([
                    ("topK", or_null(options.top_k)),
                    ("minScore", or_null(options.min_score)),
                    (
                        "queryEmbedding",
                        options
                            .query_embedding
                            .as_deref()
                            .map_or(Value::Null, numbers),
                    ),
                ]),
            ],
        );
        if text_of(at(&self.spec, "fails")) == "search" {
            return Err(AppError::new("search down"));
        }
        Ok(items(at(&self.spec, "results"))
            .iter()
            .map(|r| {
                let chunk = Chunk {
                    base: BaseChunk {
                        id: "c".to_owned(),
                        content: js(at(r, "content")),
                        content_hash: String::new(),
                        file_content_hash: None,
                        file_path: "f".to_owned(),
                        indexed_at: 0.0,
                        embedding: None,
                        read_from: Object::new(),
                    },
                    body: ChunkBody::Generic(GenericFields {
                        metadata: Object::new(),
                    }),
                };
                SearchResult {
                    chunk,
                    vector_score: 0.0,
                    rerank_score: None,
                    final_score: num(at(r, "score")),
                    matched_keywords: None,
                    match_explanation: None,
                }
            })
            .collect())
    }

    fn format_context(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        self.format(results, budget)
    }

    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        if !flag(at(&self.spec, "spans")) {
            return None;
        }
        let at_most = (num(at(&self.spec, "include")) as usize).min(results.len());
        Some(self.format(results, budget).map(|text| FormattedContext {
            text,
            included: results[..at_most].to_vec(),
            dropped: results[at_most..].to_vec(),
        }))
    }

    fn context_max_tokens(&self) -> Option<f64> {
        opt_num(at(&self.spec, "max"))
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
}

struct Soul {
    content: String,
    calls: Calls,
}

impl cb::SoulContent for Soul {
    fn get_content(&self, channel: Option<&str>) -> String {
        note(&self.calls, vec!["getContent".into(), or_null(channel)]);
        self.content.clone()
    }
}

struct Gate {
    active: bool,
    calls: Calls,
}

impl cb::AutonomyGate for Gate {
    fn is_autonomous_active(&self, chat: &str, user: Option<&str>) -> bool {
        note(
            &self.calls,
            vec!["isAutonomousActive".into(), chat.into(), or_null(user)],
        );
        self.active
    }
}

fn artifact(id: &str, kind: &str, guidance: JsString) -> RuntimeArtifact {
    RuntimeArtifact {
        id: id.into(),
        kind: RuntimeArtifactKind::from(kind),
        state: RuntimeArtifactState::from("active"),
        name: "n".into(),
        description: "d".into(),
        guidance,
        task_types: Vec::new(),
        task_patterns: Vec::new(),
        project_world_fingerprint: None,
        required_tool_names: Vec::new(),
        required_capabilities: Vec::new(),
        source_instinct_ids: Vec::new(),
        source_trajectory_ids: Vec::new(),
        stats: RuntimeArtifactStats::default(),
        shadow_activated_at: None,
        promoted_at: None,
        rejected_at: None,
        retired_at: None,
        last_state_reason: None,
        owner_scope: None,
        owner_user_id: None,
        source_evidence_at_close: None,
        created_at: 0.0,
        updated_at: 0.0,
    }
}

fn matched(artifact: RuntimeArtifact, spec: &Value) -> RuntimeArtifactMatch {
    RuntimeArtifactMatch {
        artifact,
        match_score: opt_num(at(spec, "score")).unwrap_or(0.0),
        task_type_matched: true,
        project_world_matched: flag(at(spec, "same")),
        tool_coverage: 1.0,
        keyword_coverage: 1.0,
        required_tools_satisfied: true,
        usable_for_execution_guidance: flag(at(spec, "usable")),
    }
}

struct Artifacts {
    spec: Value,
    calls: Calls,
}

impl cb::RuntimeArtifactMatcher for Artifacts {
    fn match_for_task(
        &self,
        params: &MatchForTaskParams,
    ) -> Result<RuntimeArtifactMatches, PromptError> {
        let mut p = Object::new();
        p.insert("taskDescription", params.task_description.clone());
        p.insert("taskType", params.task_type.as_str());
        if let Some(fingerprint) = &params.project_world_fingerprint {
            p.insert("projectWorldFingerprint", fingerprint.clone());
        }
        p.insert(
            "availableToolNames",
            list(
                params
                    .available_tool_names
                    .iter()
                    .map(|n| n.as_str().into())
                    .collect(),
            ),
        );
        p.insert("maxMatches", or_null(params.max_matches));
        if let Some(user) = &params.user_id {
            p.insert("userId", user.as_str());
        }
        note(&self.calls, vec!["matchForTask".into(), Value::Object(p)]);
        if flag(at(&self.spec, "fails")) {
            return Err(PromptError::Thrown("x".to_owned()));
        }
        Ok(RuntimeArtifactMatches {
            active: items(at(&self.spec, "active"))
                .iter()
                .map(|a| {
                    let made = artifact(
                        &text_of(at(a, "id")),
                        &text_of(at(a, "kind")),
                        js(at(a, "guidance")),
                    );
                    matched(made, a)
                })
                .collect(),
            shadow: items(at(&self.spec, "shadow"))
                .iter()
                .map(|id| matched(artifact(&text_of(id), "skill", "g".into()), &Value::Null))
                .collect(),
        })
    }
}

struct Insights {
    spec: Value,
    calls: Calls,
}

fn phase(value: &Value) -> TrajectoryPhaseReplay {
    TrajectoryPhaseReplay {
        phase: text_of(at(value, "phase")),
        role: text_of(at(value, "role")),
        provider: text_of(at(value, "provider")),
        model: opt_text(at(value, "model")),
        source: text_of(at(value, "source")),
        status: None,
        verifier_decision: None,
        phase_verdict: None,
        phase_verdict_score: None,
        retry_count: None,
        rollback_depth: None,
        timestamp: num(at(value, "timestamp")),
        read_from: Object::new(),
    }
}

impl cb::TrajectoryInsights for Insights {
    fn get_insights_for_task(
        &self,
        params: &InsightsParams,
    ) -> Result<TrajectoryReplayInsightResult, PromptError> {
        let mut p = Object::new();
        p.insert("taskDescription", params.task_description.clone());
        if let Some(f) = &params.project_world_fingerprint {
            p.insert("projectWorldFingerprint", f.as_str());
        }
        p.insert("maxInsights", or_null(params.max_insights));
        if let Some(u) = &params.user_id {
            p.insert("userId", u.as_str());
        }
        if let Some(id) = &params.project_id {
            p.insert("projectId", id.as_str());
        }
        note(
            &self.calls,
            vec!["getInsightsForTask".into(), Value::Object(p)],
        );
        if flag(at(&self.spec, "fails")) {
            return Err(PromptError::Thrown("x".to_owned()));
        }
        Ok(TrajectoryReplayInsightResult {
            insights: items(at(&self.spec, "insights")).iter().map(js).collect(),
            matched_trajectory_ids: Vec::new(),
        })
    }

    fn get_replay_context_for_task_run(
        &self,
        run: &str,
        chat: &str,
    ) -> Result<TaskRunReplayContextResult, PromptError> {
        note(
            &self.calls,
            vec!["getReplayContextForTaskRun".into(), run.into(), chat.into()],
        );
        let c = at(&self.spec, "context");
        let context = matches!(c, Value::Object(_)).then(|| TrajectoryReplayContext {
            project_world_fingerprint: opt_text(at(c, "projectWorldFingerprint")),
            project_world_summary: opt_js(at(c, "projectWorldSummary")),
            branch_summary: opt_js(at(c, "branchSummary")),
            verifier_summary: opt_js(at(c, "verifierSummary")),
            learned_insights: at(c, "learnedInsights")
                .as_array()
                .map(|i| i.iter().map(js).collect()),
            phase_telemetry: at(c, "phaseTelemetry")
                .as_array()
                .map(|t| t.iter().map(phase).collect()),
            read_from: Object::new(),
        });
        Ok(TaskRunReplayContextResult {
            found: flag(at(&self.spec, "found")),
            replay_context: context,
        })
    }
}

fn skill(value: &Value) -> SkillEntry {
    SkillEntry {
        manifest: SkillManifest {
            name: text_of(at(value, "name")),
            version: "1".to_owned(),
            description: "d".into(),
            author: None,
            homepage: None,
            requires: None,
            capabilities: None,
            inject: opt_text(at(value, "inject")).map(|i| SkillInject::from(i.as_str())),
            triggers: at(value, "triggers")
                .as_array()
                .map(|t| t.iter().map(js).collect()),
            read_from: Object::new(),
        },
        status: named(SkillStatus::parse, text_of(at(value, "status")).as_str()),
        tier: named(SkillTier::parse, "workspace"),
        path: String::new(),
        gate_reason: None,
        inject_withheld: None,
        body: opt_js(at(value, "body")),
    }
}

fn profile(value: &Value) -> ProfileView {
    ProfileView {
        display_name: opt_js(at(value, "displayName")),
        language: text_of(at(value, "language")),
        active_persona: text_of(at(value, "activePersona")),
        preferences: at(value, "preferences").clone(),
        context_summary: opt_js(at(value, "contextSummary")),
    }
}

fn goal_tree(nodes: &Value) -> GoalTree {
    let mut map = GoalNodes::new();
    for (i, node) in items(nodes).iter().enumerate() {
        let id = format!("n{i}");
        map.set(
            id.as_str().into(),
            GoalNode {
                id: id.as_str().into(),
                parent_id: None,
                task: js(at(node, "task")),
                depends_on: Vec::new(),
                depth: 0.0,
                status: named(GoalStatus::parse, text_of(at(node, "status")).as_str()),
                result: None,
                error: None,
                created_at: 0.0,
                updated_at: 0.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            },
        );
    }
    GoalTree {
        root_id: "r".into(),
        session_id: "s".to_owned(),
        task_description: "t".into(),
        nodes: map,
        created_at: 0.0,
        plan_summary: None,
    }
}

fn ledger_value(ledger: &cb::ArtifactLedger) -> Value {
    let ids = |v: &[String]| list(v.iter().map(|s| s.as_str().into()).collect());
    list(
        ledger
            .entries()
            .iter()
            .map(|(key, m)| {
                let value = if m.exposed_ids == ["<old>"] {
                    object([("old", true.into())])
                } else {
                    object([
                        ("activeGuidanceIds", ids(&m.active_guidance_ids)),
                        ("shadowIds", ids(&m.shadow_ids)),
                        ("exposedIds", ids(&m.exposed_ids)),
                    ])
                };
                list(vec![key.as_str().into(), value])
            })
            .collect(),
    )
}

pub fn prompt(input: &Value) -> Result<Value, PromptError> {
    let w = at(input, "world");
    let calls = Calls::default();
    let present = |key: &str| !matches!(at(w, key), Value::Null | Value::Undefined);

    let has_memory =
        !(text_of(at(w, "analysis")) == "absent" && text_of(at(w, "memories")) == "absent");
    let memory = has_memory.then(|| {
        Rc::new(Memory {
            calls: calls.clone(),
            analysis: at(w, "analysis").clone(),
            cached: at(w, "cached").clone(),
            memories: at(w, "memories").clone(),
            recalled: at(w, "recalled").clone(),
        }) as Rc<dyn sb_contracts::memory::manager::IMemoryManager>
    });

    let ledger = Rc::new(RefCell::new(cb::ArtifactLedger::default()));
    if flag(at(w, "prefill")) {
        for key in ["run-7", "chat:chat-1"] {
            ledger.borrow_mut().set(
                key.to_owned(),
                cb::MatchedArtifactIds {
                    exposed_ids: vec!["<old>".to_owned()],
                    ..Default::default()
                },
            );
        }
    }
    let goals = Rc::new(RefCell::new(LinkedHashMap::new()));
    if present("goals") {
        goals
            .borrow_mut()
            .insert("scope".to_owned(), goal_tree(at(w, "goals")));
    }

    let classify_calls = calls.clone();
    let context_calls = calls.clone();
    let worker_calls = calls.clone();
    let task_context = at(w, "taskContext").clone();
    let meta = |control_plane_only, requires_bridge, available| cb::ToolContextMetadata {
        read_only: None,
        control_plane_only,
        requires_bridge,
        available,
    };
    let deps = Rc::new(cb::ContextBuilderDeps {
        memory_manager: memory,
        rag_pipeline: present("rag").then(|| {
            Rc::new(Rag {
                spec: at(w, "rag").clone(),
                calls: calls.clone(),
            }) as Rc<dyn IRAGPipeline>
        }),
        task_execution_store: present("store").then(|| {
            Rc::new(Store {
                spec: at(w, "store").clone(),
                calls: calls.clone(),
            }) as Rc<dyn cb::TaskExecutionReader>
        }),
        soul_loader: present("soul").then(|| {
            Rc::new(Soul {
                content: text_of(at(w, "soul")),
                calls: calls.clone(),
            }) as Rc<dyn cb::SoulContent>
        }),
        dm_policy: Some(Rc::new(Gate {
            active: flag(at(w, "autonomous")),
            calls: calls.clone(),
        })),
        active_goal_trees: goals,
        project_path: "/work/game".to_owned(),
        default_language: "de".to_owned(),
        system_prompt: "BASE PROMPT".into(),
        task_classifier: Box::new(move |prompt: &JsString| {
            note(
                &classify_calls,
                vec!["classify".into(), prompt.clone().into()],
            );
            Ok(TaskClassification {
                r#type: named(TaskType::parse, "code-generation"),
                complexity: named(TaskComplexity::parse, "simple"),
                criticality: named(TaskCriticality::parse, "low"),
            })
        }),
        tool_metadata_by_name: HashMap::from([
            ("ask_user".to_owned(), meta(Some(true), None, None)),
            ("unity_x".to_owned(), meta(None, Some(true), Some(false))),
            ("unity_y".to_owned(), meta(None, Some(true), None)),
        ]),
        tool_definitions: ["file_read", "ask_user", "unity_x", "unity_y", "plain"]
            .map(str::to_owned)
            .to_vec(),
        runtime_artifact_manager: present("artifacts").then(|| {
            Rc::new(Artifacts {
                spec: at(w, "artifacts").clone(),
                calls: calls.clone(),
            }) as Rc<dyn cb::RuntimeArtifactMatcher>
        }),
        trajectory_replay_retriever: present("replay").then(|| {
            Rc::new(Insights {
                spec: at(w, "replay").clone(),
                calls: calls.clone(),
            }) as Rc<dyn cb::TrajectoryInsights>
        }),
        get_task_execution_context: present("taskContext").then(|| {
            Box::new(move || {
                note(&context_calls, vec!["getTaskExecutionContext".into()]);
                Some(cb::TaskExecutionContext {
                    chat_id: text_of(at(&task_context, "chatId")),
                    task_run_id: opt_text(at(&task_context, "taskRunId")),
                })
            }) as Box<dyn Fn() -> Option<cb::TaskExecutionContext>>
        }),
        runtime_artifact_matches: Some(ledger.clone()),
        build_worker_tool_definitions: flag(at(w, "workerTools")).then(|| {
            Box::new(move |_: &TaskClassification| {
                note(&worker_calls, vec!["buildWorkerToolDefinitions".into()]);
                vec!["worker_tool".to_owned()]
            }) as cb::collaborators::ToolNamesFn
        }),
        skill_entries: present("skills")
            .then(|| items(at(w, "skills")).iter().map(skill).collect()),
    });

    let p = at(input, "params");
    let params = cb::SystemPromptParams {
        chat_id: text_of(at(p, "chatId")),
        conversation_scope: text_of(at(p, "conversationScope")),
        identity_key: text_of(at(p, "identityKey")),
        user_id: opt_text(at(p, "userId")),
        recall_user_id: opt_text(at(p, "recallUserId")),
        channel_type: opt_text(at(p, "channelType")),
        prompt: js(at(p, "prompt")),
        persona_content: opt_js(at(p, "personaContent")),
        vault_context: opt_js(at(p, "vaultContext")),
        profile: matches!(at(p, "profile"), Value::Object(_)).then(|| profile(at(p, "profile"))),
        pre_computed_embedding: at(p, "preComputedEmbedding")
            .as_array()
            .map(|a| a.iter().map(num).collect()),
        provider_context_window: opt_num(at(p, "providerContextWindow")),
    };
    let mark = mark();
    let built = sb_rt::run(cb::build_system_prompt_with_context(deps, params)).unwrap()?;
    Ok(object([
        ("systemPrompt", built.system_prompt.into()),
        ("initialContentHashes", texts(&built.initial_content_hashes)),
        ("projectWorldSummary", or_null(built.project_world_summary)),
        (
            "projectWorldFingerprint",
            or_null(built.project_world_fingerprint),
        ),
        ("calls", list(calls.take())),
        ("ledger", ledger_value(&ledger.borrow())),
        ("logs", logs_since(&mark)),
    ]))
}

fn trace(value: &Value) -> ExecutionTrace {
    ExecutionTrace {
        provider: text_of(at(value, "provider")),
        model: opt_text(at(value, "model")),
        model_unconfirmed: None,
        role: named(ExecutionRole::parse, text_of(at(value, "role")).as_str()),
        phase: named(ExecutionPhase::parse, text_of(at(value, "phase")).as_str()),
        source: named(
            ExecutionTraceSource::parse,
            text_of(at(value, "source")).as_str(),
        ),
        reason: "r".to_owned(),
        task: TaskClassification {
            r#type: named(TaskType::parse, "code-generation"),
            complexity: named(TaskComplexity::parse, "simple"),
            criticality: named(TaskCriticality::parse, "low"),
        },
        timestamp: num(at(value, "timestamp")),
        identity_key: None,
        chat_id: opt_text(at(value, "chatId")),
        task_run_id: opt_text(at(value, "taskRunId")),
    }
}

fn outcome(value: &Value) -> PhaseOutcome {
    let t = trace(value);
    let telemetry = at(value, "telemetry");
    PhaseOutcome {
        provider: t.provider,
        model: t.model,
        model_unconfirmed: None,
        role: t.role,
        phase: t.phase,
        source: t.source,
        status: named(
            PhaseOutcomeStatus::parse,
            text_of(at(value, "status")).as_str(),
        ),
        reason: "r".into(),
        task: t.task,
        timestamp: t.timestamp,
        identity_key: None,
        chat_id: t.chat_id,
        task_run_id: t.task_run_id,
        telemetry: matches!(telemetry, Value::Object(_)).then(|| PhaseOutcomeTelemetry {
            verifier_decision: opt_text(at(telemetry, "verifierDecision"))
                .map(|v| named(VerifierDecision::parse, v.as_str())),
            phase_verdict: opt_text(at(telemetry, "phaseVerdict"))
                .map(|v| named(PhaseVerdict::parse, v.as_str())),
            phase_verdict_score: opt_num(at(telemetry, "phaseVerdictScore")),
            retry_count: opt_num(at(telemetry, "retryCount")),
            rollback_depth: opt_num(at(telemetry, "rollbackDepth")),
            ..Default::default()
        }),
        awaits_owner: None,
    }
}

struct Router {
    spec: Value,
    calls: Calls,
}

impl tr::ExecutionRecords for Router {
    fn get_recent_execution_traces(
        &self,
        limit: f64,
        key: &str,
    ) -> Option<Result<Vec<ExecutionTrace>, PromptError>> {
        let traces = at(&self.spec, "traces").as_array()?;
        note(&self.calls, vec!["traces".into(), limit.into(), key.into()]);
        Some(Ok(traces.iter().map(trace).collect()))
    }

    fn get_recent_phase_outcomes(
        &self,
        limit: f64,
        key: &str,
    ) -> Option<Result<Vec<PhaseOutcome>, PromptError>> {
        let outcomes = at(&self.spec, "outcomes").as_array()?;
        note(
            &self.calls,
            vec!["outcomes".into(), limit.into(), key.into()],
        );
        Some(Ok(outcomes.iter().map(outcome).collect()))
    }
}

struct Unlinked {
    calls: Calls,
}

impl IdentityLinkResolver for Unlinked {
    fn resolve_linked_identity(
        &self,
        channel: &str,
        user: &str,
    ) -> Result<Option<String>, PromptError> {
        note(
            &self.calls,
            vec!["resolveLinkedIdentity".into(), channel.into(), user.into()],
        );
        Ok(None)
    }
}

fn phase_value(p: &TrajectoryPhaseReplay) -> Value {
    let mut out = Object::new();
    out.insert("phase", p.phase.as_str());
    out.insert("role", p.role.as_str());
    out.insert("provider", p.provider.as_str());
    out.insert("source", p.source.as_str());
    out.insert("timestamp", p.timestamp);
    for (key, value) in [
        ("model", &p.model),
        ("status", &p.status),
        ("verifierDecision", &p.verifier_decision),
        ("phaseVerdict", &p.phase_verdict),
    ] {
        if let Some(value) = value {
            out.insert(key, value.as_str());
        }
    }
    for (key, value) in [
        ("phaseVerdictScore", p.phase_verdict_score),
        ("retryCount", p.retry_count),
        ("rollbackDepth", p.rollback_depth),
    ] {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn context_value(c: TrajectoryReplayContext) -> Value {
    let mut out = Object::new();
    if let Some(v) = c.project_world_fingerprint {
        out.insert("projectWorldFingerprint", v);
    }
    for (key, value) in [
        ("projectWorldSummary", c.project_world_summary),
        ("branchSummary", c.branch_summary),
        ("verifierSummary", c.verifier_summary),
    ] {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    if let Some(v) = c.learned_insights {
        out.insert("learnedInsights", texts(&v));
    }
    if let Some(v) = c.phase_telemetry {
        out.insert("phaseTelemetry", list(v.iter().map(phase_value).collect()));
    }
    Value::Object(out)
}

pub fn replay(w: &Value) -> Result<Value, PromptError> {
    let calls = Calls::default();
    let present = |key: &str| !matches!(at(w, key), Value::Null | Value::Undefined);
    let run = opt_text(at(w, "run"));
    let resolve_calls = calls.clone();
    let deps = Rc::new(tr::TrajectoryReplayDeps {
        trajectory_replay_retriever: present("retriever").then(|| {
            Rc::new(Insights {
                spec: at(w, "retriever").clone(),
                calls: calls.clone(),
            }) as Rc<dyn cb::TrajectoryInsights>
        }),
        task_execution_store: present("store").then(|| {
            Rc::new(Store {
                spec: at(w, "store").clone(),
                calls: calls.clone(),
            }) as Rc<dyn cb::TaskExecutionReader>
        }),
        user_profile_store: Some(Rc::new(Unlinked {
            calls: calls.clone(),
        })),
        memory_manager: (text_of(at(w, "analysis")) != "absent").then(|| {
            let how = match text_of(at(w, "analysis")).as_str() {
                "some" => "some",
                "none" => "none",
                _ => "throws",
            };
            Rc::new(Memory {
                calls: calls.clone(),
                analysis: how.into(),
                cached: at(w, "cached").clone(),
                memories: Value::Null,
                recalled: Value::Null,
            }) as Rc<dyn sb_contracts::memory::manager::IMemoryManager>
        }),
        project_path: "/work/game".to_owned(),
        provider_router: present("router").then(|| {
            Rc::new(Router {
                spec: at(w, "router").clone(),
                calls: calls.clone(),
            }) as Rc<dyn tr::ExecutionRecords>
        }),
        resolve_task_run_id: Box::new(move |chat, explicit| {
            note(
                &resolve_calls,
                vec!["resolveTaskRunId".into(), or_null(chat), or_null(explicit)],
            );
            run.clone()
        }),
    });
    let p = at(w, "params");
    let params = tr::TrajectoryReplayParams {
        chat_id: text_of(at(p, "chatId")),
        user_id: opt_text(at(p, "userId")),
        conversation_id: opt_text(at(p, "conversationId")),
        channel_type: opt_text(at(p, "channelType")),
        since_timestamp: opt_num(at(p, "sinceTimestamp")),
        task_run_id: opt_text(at(p, "taskRunId")),
    };
    let built = sb_rt::run(tr::build_trajectory_replay_context(deps, params)).unwrap()?;
    Ok(object([
        ("built", context_value(built)),
        ("calls", list(calls.take())),
    ]))
}

/// Dependencies with nothing but the base prompt: what a ported case adds to.
pub fn bare_deps() -> cb::ContextBuilderDeps {
    cb::ContextBuilderDeps {
        memory_manager: None,
        rag_pipeline: None,
        task_execution_store: None,
        soul_loader: None,
        dm_policy: None,
        active_goal_trees: Rc::default(),
        project_path: "/projects/game".to_owned(),
        default_language: "en".to_owned(),
        system_prompt: "base".into(),
        task_classifier: Box::new(|_| {
            Ok(TaskClassification {
                r#type: named(TaskType::parse, "debugging"),
                complexity: named(TaskComplexity::parse, "simple"),
                criticality: named(TaskCriticality::parse, "low"),
            })
        }),
        tool_metadata_by_name: HashMap::new(),
        tool_definitions: Vec::new(),
        runtime_artifact_manager: None,
        trajectory_replay_retriever: None,
        get_task_execution_context: None,
        runtime_artifact_matches: None,
        build_worker_tool_definitions: None,
        skill_entries: None,
    }
}
