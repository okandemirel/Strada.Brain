//! `agents/orchestrator-goal-decomposition.ts`: proactive and reactive goal decomposition during
//! a run's loop.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::billed_call::ServedUsage;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    MonitorDag, WorkspaceEvent, goal_tree_to_dag_payload,
};
use sb_contracts::goals::types::{GoalLifecycleEvent, GoalStatus, GoalTree};
use sb_contracts::traits::MonitorSink;
use sb_goals::goals::decomposition_usage::DecompositionUsageSink;
use sb_goals::goals::goal_decomposer::{
    DecomposeError, DecomposeOptions, GoalDecomposer, GoalDecompositionProviderError,
};
use sb_goals::goals::goal_feedback::{PlanMarkdownOptions, format_goal_plan_markdown};
use sb_goals::goals::goal_renderer::summarize_tree;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_log::logger::Meta;
use sb_rt::{AbortSignal, Emit, date_now, start};
use sb_session::agents::orchestrator_session_manager::{SessionManager, SessionRef};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message};

use crate::agents::liveness_hub::{LIVENESS_HEARTBEAT_MS, with_liveness_heartbeat};
use crate::error::AgentError;

/// `goalStorage.upsertTree`.
pub trait GoalTreeSink {
    fn upsert_tree(&self, tree: &GoalTree, status: &str) -> Result<(), AgentError>;
}

impl GoalTreeSink for GoalStorage {
    fn upsert_tree(&self, tree: &GoalTree, status: &str) -> Result<(), AgentError> {
        GoalStorage::upsert_tree(self, tree, Some(status))
            .map_err(|e| AgentError::other(e.to_string()))
    }
}

/// The hook a model turn bills through (`Orchestrator.recordProviderUsage`).
pub type RecordProviderUsage = Rc<
    dyn Fn(&str, Option<&TokenUsage>, Option<UsageHandler>, Option<&str>) -> Result<(), AppError>,
>;

#[derive(Clone)]
pub struct GoalDecompositionDeps {
    pub goal_decomposer: Option<Rc<GoalDecomposer>>,
    pub active_goal_trees: Rc<RefCell<LinkedHashMap<String, GoalTree>>>,
    pub session_manager: Rc<SessionManager>,
    pub monitor_lifecycle: Option<Rc<dyn MonitorSink>>,
    pub event_emitter: Option<Rc<dyn Emit<LearningEvent>>>,
    pub workspace_bus: Option<WorkspaceBus>,
    /// Best-effort goal tree persistence.
    pub goal_storage: Option<Rc<dyn GoalTreeSink>>,
    pub record_provider_usage: RecordProviderUsage,
}

/// The sink one run's decomposition calls bill to.
pub fn decomposition_usage_sink(
    record_provider_usage: RecordProviderUsage,
    on_usage: Option<UsageHandler>,
) -> DecompositionUsageSink {
    Rc::new(move |served: ServedUsage| {
        record_provider_usage(
            &served.provider,
            Some(&served.usage),
            on_usage.clone(),
            served.model.as_deref(),
        )
    })
}

fn emit_goal_event(
    event_emitter: Option<&Rc<dyn Emit<LearningEvent>>>,
    root_id: &str,
    node_id: &str,
    status: GoalStatus,
    depth: f64,
) {
    let Some(emitter) = event_emitter else { return };
    emitter.emit(&LearningEvent::GoalStatusChanged(GoalLifecycleEvent {
        root_id: root_id.to_owned(),
        node_id: node_id.to_owned(),
        status,
        depth,
        timestamp: date_now(),
    }));
}

fn emit_dag_event(
    workspace_bus: Option<&WorkspaceBus>,
    restructure: bool,
    goal_tree: &GoalTree,
    conversation_id: &str,
) {
    let Some(bus) = workspace_bus else { return };
    let payload = goal_tree_to_dag_payload(goal_tree, Some(conversation_id));
    let dag = MonitorDag {
        root_id: payload.root_id,
        nodes: payload.nodes,
        edges: payload.edges,
        conversation_id: payload.conversation_id,
    };
    bus.emit(&if restructure {
        WorkspaceEvent::MonitorDagRestructure(dag)
    } else {
        WorkspaceEvent::MonitorDagInit(dag)
    });
}

pub struct ProactiveOptions {
    pub conversation_scope: String,
    pub user_message: JsString,
    pub chat_id: String,
    pub session: SessionRef,
    pub agent_state: AgentState,
    /// The resolved language of the outage notice; `en` when not given.
    pub language: Option<String>,
    /// The run's cancel signal.
    pub signal: Option<AbortSignal>,
    pub on_usage: Option<UsageHandler>,
}

pub struct ReactiveOptions {
    pub conversation_scope: String,
    pub chat_id: String,
    pub session: SessionRef,
    pub response_text: JsString,
    pub on_usage: Option<UsageHandler>,
}

/// `decompError instanceof Error ? decompError.message : String(decompError)`, with what is
/// rethrown kept apart.
enum Failure {
    Outage(AgentError),
    Other(AgentError),
}

impl<E: Into<AgentError>> From<E> for Failure {
    fn from(error: E) -> Self {
        Failure::Other(error.into())
    }
}

/// Decomposes before the run when the message qualifies, and returns the state with the tree's
/// summary on its plan. A provider outage is told to the chat, settles the monitor as failed and
/// is returned as the error; every other failure leaves the state as it was.
pub async fn run_proactive_goal_decomposition(
    deps: GoalDecompositionDeps,
    opts: ProactiveOptions,
) -> Result<AgentState, AgentError> {
    let Some(decomposer) = deps.goal_decomposer.clone() else {
        return Ok(opts.agent_state);
    };
    if !decomposer.should_decompose(&opts.user_message) {
        return Ok(opts.agent_state);
    }
    match proactive(&deps, &opts, decomposer).await {
        Ok(state) => Ok(state),
        Err(failure) => {
            let (error, outage) = match failure {
                Failure::Outage(error) => (error, true),
                Failure::Other(error) => (error, false),
            };
            let mut meta = Meta::new();
            meta.insert("chatId", opts.chat_id.as_str());
            meta.insert("error", error.message());
            sb_log::get_logger()?.warn("Proactive goal decomposition failed", Some(meta))?;
            if !outage {
                return Ok(opts.agent_state);
            }
            let notice = get_resilience_message(
                MessageKey::ProviderAbort,
                opts.language.as_deref().unwrap_or("en"),
                None,
            )?;
            let sent = {
                let manager = deps.session_manager.clone();
                let chat_id = opts.chat_id.clone();
                let session = opts.session.clone();
                start(async move {
                    manager
                        .send_visible_assistant_notice(&chat_id, &session, &notice)
                        .await
                        .map_err(Rc::new)
                })
                .await
            };
            if let Err(notice_error) = sent {
                let mut meta = Meta::new();
                meta.insert("chatId", opts.chat_id.as_str());
                meta.insert("error", notice_error.to_string());
                sb_log::get_logger()?.warn(
                    "Failed to surface goal-decomposition provider-outage notice",
                    Some(meta),
                )?;
            }
            if let Some(monitor) = &deps.monitor_lifecycle {
                monitor.request_end(opts.conversation_scope.clone(), Some(true), None)?;
            }
            Err(error)
        }
    }
}

async fn proactive(
    deps: &GoalDecompositionDeps,
    opts: &ProactiveOptions,
    decomposer: Rc<GoalDecomposer>,
) -> Result<AgentState, Failure> {
    let options = DecomposeOptions {
        signal: opts.signal.clone(),
        on_usage: Some(decomposition_usage_sink(
            deps.record_provider_usage.clone(),
            opts.on_usage.clone(),
        )),
    };
    let scope = opts.conversation_scope.clone();
    let message = opts.user_message.clone();
    let chat_id = opts.chat_id.clone();
    let decomposed = start(with_liveness_heartbeat(
        chat_id,
        move || async move {
            decomposer
                .decompose_proactive(scope, message, options)
                .await
                .map_err(Rc::new)
        },
        None,
        LIVENESS_HEARTBEAT_MS,
    ))
    .await;
    let goal_tree = decomposed.map_err(|error| match &*error {
        DecomposeError::Provider(provider) => Failure::Outage(AgentError::Named {
            name: GoalDecompositionProviderError::NAME.to_owned(),
            message: provider.message.clone(),
        }),
        other => Failure::Other(AgentError::other(other.to_string())),
    })?;
    deps.active_goal_trees
        .borrow_mut()
        .replace(opts.conversation_scope.clone(), goal_tree.clone());
    emit_goal_event(
        deps.event_emitter.as_ref(),
        &goal_tree.root_id,
        &goal_tree.root_id,
        GoalStatus::Pending,
        0.0,
    );
    match &deps.monitor_lifecycle {
        Some(monitor) => {
            monitor.goal_decomposed(opts.conversation_scope.clone(), goal_tree.clone(), None)?
        }
        None => emit_dag_event(
            deps.workspace_bus.as_ref(),
            false,
            &goal_tree,
            &opts.conversation_scope,
        ),
    }
    // Persisting is best-effort; the display works from the events above.
    if let Some(storage) = &deps.goal_storage {
        let _ = storage.upsert_tree(&goal_tree, "executing");
    }
    let markdown = format_goal_plan_markdown(
        &goal_tree,
        &PlanMarkdownOptions {
            seed_text: Some(opts.user_message.clone()),
            updated: false,
            max_steps: None,
        },
    )?;
    send_markdown(deps, &opts.chat_id, &opts.session, markdown).await?;
    let mut plan = opts.agent_state.plan.clone().unwrap_or_default();
    plan.push_str("\n\n[Goal Tree: ");
    plan.push(&JsString::from(summarize_tree(&goal_tree).as_str()));
    plan.push_str("]");
    Ok(AgentState {
        plan: Some(plan),
        ..opts.agent_state.clone()
    })
}

/// `await sessionManager.sendVisibleAssistantMarkdown(...)`.
async fn send_markdown(
    deps: &GoalDecompositionDeps,
    chat_id: &str,
    session: &SessionRef,
    markdown: JsString,
) -> Result<(), AgentError> {
    let manager = deps.session_manager.clone();
    let chat_id = chat_id.to_owned();
    let session = session.clone();
    start(async move {
        manager
            .send_visible_assistant_markdown(&chat_id, &session, &markdown, None)
            .await
            .map_err(|e| AgentError::other(e.to_string()))
    })
    .await
}

/// Re-plans under the node that is executing when the run decides to replan. Every failure is
/// logged and swallowed.
pub async fn run_reactive_goal_decomposition(
    deps: GoalDecompositionDeps,
    opts: ReactiveOptions,
) -> Result<(), AgentError> {
    let Some(decomposer) = deps.goal_decomposer.clone() else {
        return Ok(());
    };
    if !deps
        .active_goal_trees
        .borrow()
        .contains_key(&opts.conversation_scope)
    {
        return Ok(());
    }
    if let Err(error) = reactive(&deps, &opts, decomposer).await {
        let mut meta = Meta::new();
        meta.insert("chatId", opts.chat_id.as_str());
        meta.insert("error", error.message());
        sb_log::get_logger()?.warn("Reactive goal decomposition failed", Some(meta))?;
    }
    Ok(())
}

async fn reactive(
    deps: &GoalDecompositionDeps,
    opts: &ReactiveOptions,
    decomposer: Rc<GoalDecomposer>,
) -> Result<(), AgentError> {
    let Some(goal_tree) = deps
        .active_goal_trees
        .borrow()
        .get(&opts.conversation_scope)
        .cloned()
    else {
        return Ok(());
    };
    let executing = goal_tree
        .nodes
        .iter()
        .find(|(_, node)| node.status == GoalStatus::Executing)
        .map(|(_, node)| (node.id.clone(), node.depth));
    let Some((node_id, depth)) = executing else {
        return Ok(());
    };
    emit_goal_event(
        deps.event_emitter.as_ref(),
        &goal_tree.root_id,
        &node_id,
        GoalStatus::Failed,
        depth,
    );
    let sink = decomposition_usage_sink(deps.record_provider_usage.clone(), opts.on_usage.clone());
    let tree = goal_tree.clone();
    let failing = node_id.clone();
    let response = opts.response_text.clone();
    let updated = start(async move {
        decomposer
            .decompose_reactive(tree, failing, response, Some(sink))
            .await
            .map_err(Rc::new)
    })
    .await
    .map_err(|e| AgentError::other(e.to_string()))?;
    let Some(updated) = updated else {
        let mut meta = Meta::new();
        meta.insert("chatId", opts.chat_id.as_str());
        meta.insert("nodeId", node_id.as_str());
        sb_log::get_logger()?.info(
            "Reactive decomposition skipped (depth limit reached)",
            Some(meta),
        )?;
        return Ok(());
    };
    deps.active_goal_trees
        .borrow_mut()
        .replace(opts.conversation_scope.clone(), updated.clone());
    match &deps.monitor_lifecycle {
        Some(monitor) => {
            monitor.goal_restructured(opts.conversation_scope.clone(), updated.clone(), None)?
        }
        None => emit_dag_event(
            deps.workspace_bus.as_ref(),
            true,
            &updated,
            &opts.conversation_scope,
        ),
    }
    let markdown = format_goal_plan_markdown(
        &updated,
        &PlanMarkdownOptions {
            seed_text: Some(updated.task_description.clone()),
            updated: true,
            max_steps: None,
        },
    )?;
    send_markdown(deps, &opts.chat_id, &opts.session, markdown).await
}
