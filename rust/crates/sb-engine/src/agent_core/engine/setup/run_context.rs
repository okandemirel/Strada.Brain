//! `setupAgentCoreRun`: the per-run setup helpers composed into what the spine carries and what
//! the port closes over.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::tasks::types::{TaskUsageEvent, TaskWorkspacePolicy};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::engine::instinct_scope::{instinct_scope_key, instinct_user_id_of};
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_prompt::agents::orchestrator_context_builder::context::assembler::{
    SystemPromptParams, build_system_prompt_with_context,
};
use sb_prompt::agents::orchestrator_text_utils::identity::{
    resolve_conversation_owner, resolve_conversation_scope, resolve_identity_key,
};
use sb_prompt::agents::orchestrator_text_utils::profile_prompt::ProfileView;
use sb_records::metrics::metrics_recorder::TaskStart;
use sb_records::metrics::metrics_types::TaskType;
use sb_rt::{date_now, start};
use sb_session::agents::memory_refresher::RefresherIdentity;
use sb_session::agents::recall_ledger::{RECALL_LEDGER_MAX_CHARS, RecallLedger};
use sb_turn::agents::orchestrator_autonomy_tracker::{
    CreateAutonomyBundleParams, ErrorLearning, conformance_applies_to, create_autonomy_bundle,
};
use sb_turn::agents::orchestrator_intervention_pipeline::WorkerRunCollector;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy;
use sb_turn::agents::providers::selection::chosen_provider::with_assignment;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournalSnapshot;
use sb_verify::agents::autonomy::run_design_doc::current_run_design_doc;
use sb_verify::agents::autonomy::strada_conformance::conformance_project_path;

use super::deps::SetupDeps;
use super::personalization::load_run_personalization;
use super::prompt::compute_vault_context;
use super::provider_pin::resolve_provider_pin;
use crate::agent_core::engine::budget::{
    get_background_epoch_iteration_limit, get_interactive_iteration_limit,
};
use crate::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use crate::agent_core::runner::orchestrator_port::{AgentRunSetupInput, RunSetup};

/// `previous.learnedInsights` and `previous.verifierSummary` of the snapshot the session holds,
/// whatever wrote it.
fn journal_snapshot(held: &Value) -> Result<Option<ExecutionJournalSnapshot>, AppError> {
    if !sb_js::json::truthy(held) {
        return Ok(None);
    }
    let member = |name: &str| held.as_object().and_then(|o| o.get(name));
    let learned_insights = match member("learnedInsights") {
        Some(Value::Array(items)) => items
            .iter()
            .take(50)
            .filter_map(|v| v.as_str().cloned())
            .collect(),
        // A string has `slice` too, and its characters are iterated.
        Some(Value::String(text)) => text
            .slice(0, Some(50))
            .units()
            .split_inclusive(|u| !(0xd800..0xdc00).contains(u))
            .map(|c| JsString::from_units(c.to_vec()))
            .collect(),
        Some(other) if sb_js::json::truthy(other) => {
            return Err(crate::error::js_error(sb_js::JsError {
                kind: sb_js::ErrorKind::TypeError,
                message: "previous.learnedInsights.slice is not a function".to_owned(),
            }));
        }
        _ => Vec::new(),
    };
    Ok(Some(ExecutionJournalSnapshot {
        branch_summary: member("branchSummary").and_then(Value::as_str).cloned(),
        verifier_summary: member("verifierSummary").and_then(Value::as_str).cloned(),
        learned_insights,
    }))
}

/// The run request's sink, which the original only casts.
fn worker_usage(event: TaskUsageEvent) -> WorkerUsageEvent {
    WorkerUsageEvent {
        provider: event.provider,
        model: event.model,
        input_tokens: event.input_tokens,
        output_tokens: event.output_tokens,
        cache_creation_input_tokens: event.cache_creation_input_tokens,
        cache_read_input_tokens: event.cache_read_input_tokens,
    }
}

pub fn progress_language(code: &str) -> ProgressLanguage {
    match code {
        "tr" => ProgressLanguage::Tr,
        "ja" => ProgressLanguage::Ja,
        "ko" => ProgressLanguage::Ko,
        "zh" => ProgressLanguage::Zh,
        "de" => ProgressLanguage::De,
        "es" => ProgressLanguage::Es,
        "fr" => ProgressLanguage::Fr,
        _ => ProgressLanguage::En,
    }
}

/// `queryText.replace(/\s+/g, " ").trim().slice(0, Some(80)) || "Task"`.
fn progress_title(query: &JsString) -> JsString {
    let is_space = |unit: u16| char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space);
    let mut collapsed: Vec<u16> = Vec::with_capacity(query.len());
    for &unit in query.units() {
        if !is_space(unit) {
            collapsed.push(unit);
        } else if collapsed.last() != Some(&u16::from(b' ')) {
            collapsed.push(u16::from(b' '));
        }
    }
    let title = JsString::from_units(sb_js::trim_units(&collapsed).to_vec()).slice(0, Some(80));
    if title.is_empty() {
        JsString::from("Task")
    } else {
        title
    }
}

/// Sets up one run. `iteration_health` and `health_adapter` are the ones the failure ledger's
/// core reads, so that the ledger's verdict rules see what the spine records.
pub async fn setup_agent_core_run(
    deps: Rc<dyn SetupDeps>,
    request: AgentRunSetupInput,
    iteration_health: Rc<IterationHealthTracker>,
    health_adapter: Rc<IterationHealthCoreAdapter>,
) -> Result<(RunSetup, Rc<EngineRunContext>), AppError> {
    let chat_id = request.chat_id.clone();
    let is_interactive = request.mode == RunnerMode::Interactive;
    // The run scope may have resolved the identity already.
    let identity_key = match deps
        .get_task_execution_context()
        .and_then(|c| c.identity_key)
    {
        Some(key) => key,
        None => {
            let store = deps.setup_profile_store();
            resolve_identity_key(
                &chat_id,
                request.user_id.as_deref(),
                request.conversation_id.as_deref(),
                store.as_deref().map(|s| s.identity_links()),
                Some(&request.channel_type),
            )
            .map_err(|e| AppError::new(e.to_string()))?
        }
    };
    let query_text = request.prompt.clone();
    let pin = resolve_provider_pin(Rc::clone(&deps), &request).await?;
    let fallback_provider = match &pin.provider {
        Some(provider) => Rc::clone(provider),
        None => deps.provider_manager().get_provider(&identity_key)?,
    };
    let fixed_execution_strategy: Option<SupervisorExecutionStrategy> =
        match (pin.provider_name.as_deref(), &pin.provider) {
            (Some(name), Some(provider)) if !name.is_empty() => Some(with_assignment(
                deps.build_fixed_supervisor_execution_strategy(
                    &query_text,
                    &identity_key,
                    name,
                    pin.model_id.as_deref(),
                    Rc::clone(provider),
                )?,
                pin.substitution.as_ref(),
            )),
            _ => None,
        };
    // A worker run gets a fresh session, so that parallel runs on one chat never collide.
    let session = if is_interactive {
        deps.session_manager()
            .get_or_create_session(&chat_id)
            .map_err(|e| AppError::new(e.to_string()))?
    } else {
        deps.build_fresh_run_session(
            &request,
            &query_text,
            fallback_provider.capabilities().vision,
        )?
    };
    let conversation_scope =
        resolve_conversation_scope(&chat_id, request.conversation_id.as_deref());

    // A sub-goal run joins its parent's monitor episode; the join is the last step of setup.
    let worker_monitor_scope = request
        .monitor_scope
        .as_deref()
        .map(sb_js::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let joins_parent_episode = worker_monitor_scope
        .as_deref()
        .is_some_and(|s| s != conversation_scope);

    let personalization = start(load_run_personalization(
        Rc::clone(&deps),
        chat_id.clone(),
        identity_key.clone(),
        query_text.clone(),
        request.user_id.clone(),
        Some(request.channel_type.clone()),
    ))
    .await?;
    let profile = personalization.profile;

    let vault_context = start(compute_vault_context(Rc::clone(&deps), query_text.clone())).await?;
    let built = start(build_system_prompt_with_context(
        deps.get_context_builder_context(),
        SystemPromptParams {
            chat_id: chat_id.clone(),
            conversation_scope: conversation_scope.clone(),
            identity_key: identity_key.clone(),
            channel_type: Some(request.channel_type.clone()),
            // Interactive only: it drives the autonomous-mode directive.
            user_id: request.user_id.clone().filter(|_| is_interactive),
            // Recall is scoped to the person on every route.
            recall_user_id: request.user_id.clone(),
            prompt: query_text.clone(),
            persona_content: personalization.persona_content,
            vault_context: Some(vault_context),
            profile: profile.as_ref().map(ProfileView::from),
            pre_computed_embedding: personalization.pre_computed_embedding,
            provider_context_window: None,
        },
    ))
    .await
    .map_err(|e| AppError::new(e.to_string()))?;

    let mut system_prompt = built.system_prompt;
    let mut learned_insights: Vec<JsString> = Vec::new();
    let mut matched_instinct_ids: Vec<String> = Vec::new();
    // Learning is retrieved for the user alone; a delegated run names its caller.
    let instinct_user_id =
        instinct_user_id_of(request.user_id.as_deref(), request.instinct_owner.as_ref())
            .map(str::to_owned);
    if let Some(retriever) = deps.instinct_retriever() {
        // A retrieval failure is not fatal.
        let retrieval =
            retriever.get_insights_for_task(query_text.clone(), None, instinct_user_id.clone());
        let retrieved = start(async move { retrieval.await.map_err(|_| ()) }).await;
        if let Ok(found) = retrieved {
            matched_instinct_ids = found.matched_instinct_ids;
            if !found.insights.is_empty() {
                system_prompt.push_str("\n\n## Learned Insights\n");
                system_prompt.push(&sb_js::js_join(&found.insights, "\n"));
                system_prompt.push_str("\n");
                learned_insights = found.insights;
            }
        }
    }
    let task_run_id = || {
        deps.get_task_execution_context()
            .and_then(|c| c.task_run_id)
    };
    // Scoped to the run, not the chat: sibling nodes share one chat id.
    let scope_key = instinct_scope_key(&chat_id, task_run_id().as_deref());
    deps.current_session_instinct_ids()
        .borrow_mut()
        .insert(scope_key, matched_instinct_ids.clone());
    if !matched_instinct_ids.is_empty() {
        deps.note_guidance_shown(&chat_id, &matched_instinct_ids, task_run_id().as_deref())?;
    }

    let manager = deps.session_manager();
    let extracted = manager
        .extract_last_user_message(&session)
        .map_err(|e| AppError::new(e.to_string()))?;
    let last_user_message = if extracted.is_empty() {
        query_text.clone()
    } else {
        extracted
    };
    // Recovery learns on the engine the run uses.
    let error_learning_hooks = deps.error_learning_hooks();
    let context = deps.get_context_builder_context();
    let error_learning = error_learning_hooks.map(|hooks| {
        let deps = Rc::clone(&deps);
        ErrorLearning {
            hooks,
            session_id: Some(chat_id.clone()),
            resolve_task_run_id: Some(Rc::new(move || {
                deps.get_task_execution_context()
                    .and_then(|c| c.task_run_id)
            })),
            user_id: instinct_user_id.clone(),
        }
    });
    let iteration_budget = if is_interactive {
        get_interactive_iteration_limit(&deps.budget_deps())
    } else {
        get_background_epoch_iteration_limit(&deps.budget_deps())
    };
    let strada_deps = deps.strada_deps();
    let lease_path = request.workspace_lease.as_ref().map(|l| l.path());
    let source_root = deps.project_path();
    let project_path =
        conformance_project_path(lease_path.as_deref(), source_root.as_deref()).map(str::to_owned);
    let design_doc = current_run_design_doc();
    let previous_journal_snapshot = match deps.journal_snapshot_of(&session) {
        Some(held) => journal_snapshot(&held)?,
        None => None,
    };
    let real_tree = request.workspace_policy == Some(TaskWorkspacePolicy::None);
    let thresholds = deps.loop_thresholds();
    let metadata = Rc::clone(&context);
    // The live registry: a writer the lists do not name still ends a read-only streak.
    let tool_metadata = deps.live_tool_read_only().unwrap_or_else(|| {
        Box::new(move |name| {
            metadata
                .tool_metadata_by_name
                .get(name)
                .and_then(|m| m.read_only)
        })
    });
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        prompt: last_user_message.clone(),
        error_learning,
        iteration_budget,
        strada_deps,
        project_path,
        design_doc,
        project_world_summary: built.project_world_summary.as_deref().map(JsString::from),
        project_world_fingerprint: built.project_world_fingerprint.clone(),
        include_control_loop_tracker: true,
        previous_journal_snapshot,
        conformance_enabled: Some(conformance_applies_to(
            real_tree.then_some("none"),
            deps.conformance_enabled(),
        )),
        conformance_framework_paths_only: deps.conformance_framework_paths_only(),
        loop_fingerprint_threshold: thresholds.fingerprint_threshold,
        loop_fingerprint_window: thresholds.fingerprint_window,
        loop_density_threshold: thresholds.density_threshold,
        loop_density_window: thresholds.density_window,
        loop_max_recovery_episodes: thresholds.max_recovery_episodes,
        loop_stale_analysis_threshold: thresholds.stale_analysis_threshold,
        loop_hard_cap_replan: thresholds.hard_cap_replan,
        loop_hard_cap_block: thresholds.hard_cap_block,
        tool_metadata: Some(tool_metadata),
    })?;

    // The refresher recalls for this person, this chat and this project.
    let memory_refresher = manager.create_memory_refresher(
        &built.initial_content_hashes,
        Some(chat_id.clone()),
        Some(&RefresherIdentity {
            user_id: request.user_id.clone(),
            instinct_owner: request.instinct_owner.clone(),
            project_id: deps.project_path(),
        }),
    );
    let metric_id = match deps.metrics_recorder() {
        Some(recorder) => Some(
            recorder.start_task(TaskStart {
                session_id: chat_id.clone(),
                task_description: last_user_message.slice(0, Some(200)),
                task_type: if is_interactive {
                    TaskType::Interactive
                } else if request
                    .parent_metric_id
                    .as_deref()
                    .is_some_and(|p| !p.is_empty())
                {
                    TaskType::Subtask
                } else {
                    TaskType::Background
                },
                parent_task_id: request.parent_metric_id.clone(),
                instinct_ids: Some(matched_instinct_ids.clone()),
            })?,
        ),
        None => None,
    };

    let on_usage = request.on_usage.clone().map(|on_usage| {
        Rc::new(move |event: TaskUsageEvent| on_usage(worker_usage(event))) as Rc<dyn Fn(_) -> _>
    });
    let execution_journal = Rc::new(RefCell::new(bundle.execution_journal));
    let project_world_fingerprint = built
        .project_world_fingerprint
        .as_ref()
        .map(JsString::to_string_lossy);
    let memory_owner_id = if is_interactive {
        session.borrow().memory_owner_id.clone()
    } else {
        resolve_conversation_owner(
            request.user_id.as_deref(),
            request.conversation_id.as_deref(),
        )
    };
    let default_language = deps.default_language();
    let run_ctx = Rc::new(EngineRunContext {
        on_usage,
        iteration_health: Rc::clone(&iteration_health),
        health_adapter,
        session: session.clone(),
        request_text: last_user_message,
        chat_id: chat_id.clone(),
        metric_id: metric_id.clone(),
        tool_exec_mode: if is_interactive {
            ToolExecutionMode::Interactive
        } else if request.mode == RunnerMode::SupervisorNode {
            ToolExecutionMode::Delegated
        } else {
            ToolExecutionMode::Background
        },
        workspace_lease: request.workspace_lease.clone(),
        workspace_lease_retained: request.workspace_lease_retained,
        goal_context: request.goal_context.clone(),
        real_tree_run: real_tree,
        execution_journal: Rc::clone(&execution_journal),
        self_verification: Rc::new(RefCell::new(bundle.self_verification)),
        strada_conformance: Rc::new(bundle.strada_conformance),
        error_recovery: Rc::new(bundle.error_recovery),
        task_planner: Rc::new(RefCell::new(bundle.task_planner)),
        control_loop_tracker: bundle
            .control_loop_tracker
            .map(|t| Rc::new(RefCell::new(t))),
        system_prompt: RefCell::new(system_prompt.clone()),
        goals_decomposed: Cell::new(false),
        restrict_to_progress_tools: Cell::new(false),
        identity_key: identity_key.clone(),
        user_id: request.user_id.clone(),
        memory_owner_id,
        channel_type: Some(request.channel_type.clone()),
        attachments: request.attachments.clone(),
        conversation_scope: Some(conversation_scope.clone()),
        project_world_fingerprint,
        execution_strategy: RefCell::new(None),
        last_assignment: RefCell::new(None),
        last_tool_names: RefCell::new(Vec::new()),
        last_provider_capabilities: RefCell::new(None),
        cumulative_output_tokens: Cell::new(0.0),
        task_started_at_ms: date_now(),
        progress_language: progress_language(&default_language),
        progress_title: progress_title(&query_text),
        // Worker progress is surfaced by the event bus, not by this sink.
        emit_progress: Rc::new(|_| Ok(())),
        worker_collector: (!is_interactive)
            .then(|| Rc::new(RefCell::new(WorkerRunCollector::default()))),
        profile_language: profile.map(|p| p.language),
        joins_parent_episode,
        worker_monitor_scope: worker_monitor_scope.clone(),
        memory_refresher: memory_refresher.clone(),
        recall_ledger: RefCell::new(RecallLedger::new(RECALL_LEDGER_MAX_CHARS)),
        fixed_execution_strategy,
        plain_loop_step_index: Cell::new(0.0),
    });

    let setup = RunSetup {
        system_prompt,
        session,
        execution_journal,
        memory_refresher,
        identity_key,
        fallback_provider,
        iteration_health,
        metric_id: metric_id.unwrap_or_default(),
        enable_goal_detection: deps.task_manager().is_some(),
        learned_insights: Some(learned_insights),
        instinct_user_id,
    };

    if joins_parent_episode && let Some(monitor) = deps.monitor_lifecycle() {
        monitor.join_episode(
            conversation_scope,
            query_text.to_string_lossy(),
            worker_monitor_scope,
        )?;
    }

    Ok((setup, run_ctx))
}
