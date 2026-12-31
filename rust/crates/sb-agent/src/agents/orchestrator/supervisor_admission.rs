//! Whether a request goes through the supervisor, and the call that takes it there.

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTraceSource, TaskClassification, TaskComplexity, TaskType,
};
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::supervisor::supervisor_types::{
    NodeWorkspaces, WorkerExecutionEnvelope, WorkerUsageEvent, WorkspacePolicy,
};
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::goals::tree_shape::warrants_supervisor;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::{
    OnGoalDecomposed, ReportUpdate, SupervisorContext, SupervisorResult,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agents::orchestrator_supervisor_budget::supervisor_run_budget;
use sb_goals::supervisor::supervisor_feedback::{
    ActivationNarrative, build_supervisor_activation_narrative,
};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_js::trim_units;
use sb_log::Meta;
use sb_prompt::agents::orchestrator_text_utils::identity::{
    IdentityLinkResolver, resolve_conversation_scope, resolve_identity_key,
};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, SubstitutionRequest, picked_provider,
};
use sb_rt::{AbortSignal, start, yield_now};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_turn::agents::orchestrator_supervisor_fallback::{
    SupervisorFallbackTarget, announce_supervisor_fallback,
};
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::assign::{
    CatalogAssignmentMetadata, build_catalog_assignment_metadata,
    build_static_supervisor_assignment,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::role_prompt;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    ProviderRouting, SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
    SupervisorRoutingContext,
};
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;

use super::multimodal::is_vision_image;
use super::{
    ComplexityThreshold, DEFAULT_IMAGE_PROMPT, Orchestrator, SupervisorAdmissionReason,
    build_user_content,
};
use crate::agents::orchestrator_goal_decomposition::{
    RecordProviderUsage, decomposition_usage_sink,
};
use crate::error::AgentError;

/// `onActivated`. A handler that returns nothing answers a ready value.
pub type ActivationHandler =
    Rc<dyn Fn(ActivationNarrative) -> LocalFuture<'static, Result<(), AppError>>>;

#[derive(Clone, Default)]
pub struct SupervisorAdmissionRequest {
    pub prompt: JsString,
    pub chat_id: String,
    pub channel_type: Option<String>,
    pub user_id: Option<String>,
    pub conversation_id: Option<String>,
    pub signal: Option<AbortSignal>,
    pub goal_tree: Option<GoalTree>,
    pub user_content: Option<UserContent>,
    pub attachments: Option<Vec<Attachment>>,
    pub task_run_id: Option<String>,
    pub on_usage: Option<UsageHandler>,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub workspace_policy: Option<WorkspacePolicy>,
    pub node_workspaces: Option<NodeWorkspaces>,
    pub on_activated: Option<ActivationHandler>,
    pub report_update: Option<ReportUpdate>,
    pub on_goal_decomposed: Option<OnGoalDecomposed>,
    pub on_liveness: Option<Rc<dyn Fn()>>,
}

#[derive(Clone)]
pub enum SupervisorAdmissionDecision {
    /// Path "supervisor", reason "eligible".
    Supervisor(SupervisorResult),
    /// Path "direct_worker", the only fallback there is.
    DirectWorker(SupervisorAdmissionReason),
}

impl SupervisorAdmissionDecision {
    pub fn path(&self) -> &'static str {
        match self {
            Self::Supervisor(_) => "supervisor",
            Self::DirectWorker(_) => "direct_worker",
        }
    }

    pub fn reason(&self) -> SupervisorAdmissionReason {
        match self {
            Self::Supervisor(_) => SupervisorAdmissionReason::Eligible,
            Self::DirectWorker(reason) => *reason,
        }
    }
}

fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(trim_units(text.units()).to_vec())
}

fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

fn extract_prompt_text(content: Option<&UserContent>) -> Result<JsString, AgentError> {
    let blocks = match content {
        Some(UserContent::Text(text)) => return Ok(trimmed(text)),
        Some(UserContent::Blocks(blocks)) => blocks,
        None => return Ok(JsString::new()),
    };
    let mut parts = Vec::new();
    for block in blocks {
        let part = match block {
            MessageContent::Text { text } => trimmed(text),
            MessageContent::ToolResult { content, .. } => trimmed(content),
            MessageContent::ToolUse { name, input, .. } => {
                let input = match input {
                    Value::Undefined => "undefined".to_owned(),
                    other => stringify(other)?,
                };
                JsString::from(format!("{name}({input})").as_str())
            }
            MessageContent::Image { .. } => continue,
        };
        if !part.is_empty() {
            parts.push(part);
        }
    }
    Ok(join(&parts, "\n"))
}

fn describe_attachment(attachment: &Attachment) -> String {
    let label = match attachment.r#type {
        AttachmentType::Image => "Image attachment",
        AttachmentType::Audio => "Audio attachment",
        AttachmentType::Video => "Video attachment",
        AttachmentType::Document => "Document attachment",
        AttachmentType::File => "File attachment",
    };
    let name = sb_js::trim(&attachment.name);
    let name = if name.is_empty() { "unnamed" } else { name };
    let mime = attachment.mime_type.as_deref().map(sb_js::trim);
    let mime = mime.filter(|m| !m.is_empty()).unwrap_or("unknown");
    format!("{label}: {name} ({mime})")
}

fn attachment_notes(params: &SupervisorAdmissionRequest) -> Vec<String> {
    let notes: Vec<String> = params
        .attachments
        .iter()
        .flatten()
        .map(describe_attachment)
        .collect();
    if !notes.is_empty() {
        return notes;
    }
    if let Some(UserContent::Blocks(blocks)) = &params.user_content {
        let images = blocks
            .iter()
            .filter(|b| matches!(b, MessageContent::Image { .. }))
            .count();
        if images > 0 {
            let plural = if images == 1 { "" } else { "s" };
            return vec![format!(
                "Image attachment{plural} available for analysis ({images})"
            )];
        }
    }
    Vec::new()
}

/// The prompt, the text of the content, or the default image prompt.
fn base_prompt_text(params: &SupervisorAdmissionRequest) -> Result<JsString, AgentError> {
    let mut base = trimmed(&params.prompt);
    if base.is_empty() {
        base = extract_prompt_text(params.user_content.as_ref())?;
    }
    if base.is_empty() {
        base = JsString::from(DEFAULT_IMAGE_PROMPT);
    }
    Ok(base)
}

fn bullet_list(title: &str, notes: &[String]) -> String {
    let lines: Vec<String> = notes.iter().map(|note| format!("- {note}")).collect();
    format!("{title}\n{}", lines.join("\n"))
}

fn planning_prompt(params: &SupervisorAdmissionRequest) -> Result<JsString, AgentError> {
    let mut prompt = base_prompt_text(params)?;
    let notes = attachment_notes(params);
    if !notes.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&bullet_list("Available inputs:", &notes));
    }
    Ok(prompt)
}

fn append_attachment_notes(
    content: &[MessageContent],
    attachments: Option<&[Attachment]>,
) -> Vec<MessageContent> {
    let notes: Vec<String> = attachments
        .unwrap_or_default()
        .iter()
        .filter(|a| !is_vision_image(a))
        .map(describe_attachment)
        .collect();
    let mut updated = content.to_vec();
    if notes.is_empty() {
        return updated;
    }
    let supplement = JsString::from(bullet_list("Additional attachments:", &notes).as_str());
    let texts: Vec<&JsString> = content
        .iter()
        .filter_map(|block| match block {
            MessageContent::Text { text } => Some(text),
            _ => None,
        })
        .collect();
    let Some(first) = content
        .iter()
        .position(|b| matches!(b, MessageContent::Text { .. }))
    else {
        updated.insert(0, MessageContent::Text { text: supplement });
        return updated;
    };
    let included = |note: &String| {
        let note = JsString::from(note.as_str());
        texts.iter().any(|text| text.index_of(&note, 0).is_some())
    };
    if notes.iter().all(included) {
        return updated;
    }
    if let Some(MessageContent::Text { text }) = updated.get_mut(first) {
        if trim_units(text.units()).is_empty() {
            *text = supplement;
        } else {
            text.push_str("\n\n");
            text.push(&supplement);
        }
    }
    updated
}

/// What the planning model is shown of a multimodal request; `None` without an image.
fn grounding_content(
    params: &SupervisorAdmissionRequest,
) -> Result<Option<Vec<MessageContent>>, AgentError> {
    let attachments = params.attachments.as_deref();
    if let Some(UserContent::Blocks(blocks)) = &params.user_content
        && blocks
            .iter()
            .any(|b| matches!(b, MessageContent::Image { .. }))
    {
        return Ok(Some(append_attachment_notes(blocks, attachments)));
    }
    if !attachments.unwrap_or_default().iter().any(is_vision_image) {
        return Ok(None);
    }
    Ok(
        match build_user_content(&base_prompt_text(params)?, attachments, true) {
            UserContent::Blocks(blocks) => Some(blocks),
            UserContent::Text(_) => None,
        },
    )
}

fn has_rich_input(params: &SupervisorAdmissionRequest) -> bool {
    if let Some(UserContent::Blocks(blocks)) = &params.user_content
        && blocks
            .iter()
            .any(|b| !matches!(b, MessageContent::Text { .. }))
    {
        return true;
    }
    params.attachments.as_ref().is_some_and(|a| !a.is_empty())
}

/// `String(err)`.
fn error_string(error: &AppError) -> String {
    match (error.name.is_empty(), error.message.is_empty()) {
        (true, _) => error.message.clone(),
        (false, true) => error.name.clone(),
        (false, false) => format!("{}: {}", error.name, error.message),
    }
}

/// Frees the busy scope however the admission ends.
struct BusyScope<'a> {
    orchestrator: &'a Orchestrator,
    scope: String,
}

impl Drop for BusyScope<'_> {
    fn drop(&mut self) {
        self.orchestrator
            .active_supervisor_scopes
            .borrow_mut()
            .remove(&self.scope);
    }
}

/// `resolveSupervisorScope`: one supervisor run per conversation at a time.
pub(super) fn supervisor_scope(
    chat_id: &str,
    channel_type: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<String, AgentError> {
    Ok(stringify(&Value::Array(vec![
        Value::from(channel_type.map_or("", sb_js::trim)),
        Value::from(resolve_conversation_scope(chat_id, conversation_id).as_str()),
    ]))?)
}

const GROUNDING_SYSTEM_PROMPT: &str = "You are preparing internal planning context for a task orchestrator. \
Summarize only grounded facts from the user's multimodal input. \
Include visible UI states, errors, labels, filenames, and constraints that matter for task decomposition. \
Do not solve the task, ask follow-up questions, or invent unseen details. \
Respond in at most 6 short bullet points.";

impl Orchestrator {
    pub(crate) fn should_activate_supervisor(&self, classification: &TaskClassification) -> bool {
        if classification.r#type == TaskType::Conversational {
            return false;
        }
        match self.supervisor_complexity_threshold {
            ComplexityThreshold::Moderate => matches!(
                classification.complexity,
                TaskComplexity::Moderate | TaskComplexity::Complex
            ),
            ComplexityThreshold::Complex => classification.complexity == TaskComplexity::Complex,
        }
    }

    /// `selectSupervisorPlanningProvider`, as the ported tests reach it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn planning_provider_for_tests(
        &self,
        identity_key: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.select_supervisor_planning_provider(identity_key)
    }

    fn select_supervisor_planning_provider(
        &self,
        identity_key: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        let manager = &self.provider_manager;
        let active = manager.get_active_info(identity_key)?.unwrap_or_default();
        let raw_name = active.provider_name.clone().unwrap_or_default();
        let name = canonicalize_provider_name(active.provider_name.as_deref()).unwrap_or(raw_name);
        let preferred =
            match manager.get_primary_provider_by_name(&name, active.model.as_deref())? {
                Some(provider) => provider,
                None => manager.get_provider(identity_key)?,
            };
        if preferred.capabilities().vision {
            let request = SubstitutionRequest {
                model: active.model.clone(),
                identity_key: Some(identity_key.to_owned()),
                held: Some(false),
                ..SubstitutionRequest::new(WorkloadType::Planning, name.clone())
            };
            let providers: &dyn PickedProviders = manager.as_ref();
            let chosen = picked_provider(providers, &request, Some(std::slice::from_ref(&name)))?;
            return Ok(Some(chosen.map_or(preferred, |(_, provider)| provider)));
        }

        for candidate in manager.list_execution_candidates(identity_key)? {
            let model = candidate.default_model.as_deref();
            let capabilities = manager.get_provider_capabilities(&candidate.name, model)?;
            if !capabilities.is_some_and(|c| c.vision) {
                continue;
            }
            let provider = match manager.get_primary_provider_by_name(&candidate.name, model)? {
                Some(provider) => Some(provider),
                None => manager.get_provider_by_name(&candidate.name, model)?,
            };
            if let Some(provider) = provider.filter(|p| p.capabilities().vision) {
                return Ok(Some(provider));
            }
        }
        Ok(None)
    }

    /// The planning prompt with what a vision model sees in the attachments.
    async fn resolve_grounded_planning_prompt(
        self: Rc<Self>,
        params: SupervisorAdmissionRequest,
        coarse: JsString,
    ) -> Result<Option<JsString>, AgentError> {
        let Some(content) = grounding_content(&params)? else {
            return Ok(None);
        };
        let identity_key = resolve_identity_key(
            &params.chat_id,
            params.user_id.as_deref(),
            params.conversation_id.as_deref(),
            self.user_profile_store
                .as_deref()
                .map(|store| store as &dyn IdentityLinkResolver),
            params.channel_type.as_deref(),
        )?;
        let Some(provider) = self
            .select_supervisor_planning_provider(&identity_key)?
            .filter(|p| p.capabilities().vision)
        else {
            return Ok(None);
        };

        let asked = provider.clone();
        let system = JsString::from(GROUNDING_SYSTEM_PROMPT);
        let messages = vec![ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(content),
        })];
        let response =
            start(async move { asked.chat(&system, messages, Vec::new(), None).await }).await;
        let grounded = response.and_then(|response| {
            let served = response.served_by.as_ref();
            self.record_provider_usage(
                &served.map_or_else(|| provider.name(), |s| s.provider.clone()),
                response.usage.as_ref(),
                params.on_usage.as_ref(),
                served.and_then(|s| s.model.as_deref()),
            )?;
            Ok(trimmed(&strip_internal_decision_markers(Some(
                &response.text,
            ))))
        });
        match grounded {
            Ok(context) if context.is_empty() => Ok(None),
            Ok(context) => {
                let mut prompt = coarse;
                prompt.push_str("\n\nGrounded multimodal context:\n");
                prompt.push(&context);
                Ok(Some(prompt))
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("chatId", params.chat_id.as_str());
                meta.insert("error", error.message.as_str());
                sb_log::get_logger()?.warn(
                    "Failed to ground supervisor multimodal planning context",
                    Some(meta),
                )?;
                Ok(None)
            }
        }
    }

    pub async fn evaluate_supervisor_admission(
        self: Rc<Self>,
        params: SupervisorAdmissionRequest,
    ) -> Result<SupervisorAdmissionDecision, AgentError> {
        use SupervisorAdmissionDecision::DirectWorker;
        use SupervisorAdmissionReason as Reason;

        let coarse = planning_prompt(&params)?;
        let reground = has_rich_input(&params);
        let goal_tree = (!reground).then(|| params.goal_tree.clone()).flatten();
        let Some(brain) = self.supervisor_brain.clone() else {
            return Ok(DirectWorker(Reason::Unavailable));
        };

        let classification = self.task_classifier.classify(&coarse.to_string_lossy());
        if !warrants_supervisor(params.goal_tree.as_ref())
            && !self.should_activate_supervisor(&classification)
        {
            return Ok(DirectWorker(Reason::LowComplexity));
        }

        let mut prompt = coarse.clone();
        let budget = supervisor_run_budget(self.budget_manager_source());
        if reground {
            let (this, request) = (self.clone(), params.clone());
            let grounded = budget
                .within(|_| start(this.resolve_grounded_planning_prompt(request, coarse)))?
                .await?;
            let Some(grounded) = grounded else {
                return Ok(DirectWorker(Reason::MultimodalPassthrough));
            };
            prompt = grounded;
        }

        if !brain.should_execute(prompt.to_string_lossy(), goal_tree.clone())? {
            return Ok(DirectWorker(Reason::NotDecomposable));
        }

        let scope = supervisor_scope(
            &params.chat_id,
            params.channel_type.as_deref(),
            params.conversation_id.as_deref(),
        )?;
        if self.active_supervisor_scopes.borrow().contains(&scope) {
            return Ok(DirectWorker(Reason::Busy));
        }
        self.active_supervisor_scopes
            .borrow_mut()
            .insert(scope.clone());
        let _busy = BusyScope {
            orchestrator: &self,
            scope,
        };

        let activation = build_supervisor_activation_narrative(&params.prompt);
        // A failure of the announcement is dropped.
        let _ = match &params.on_activated {
            Some(handler) => start(handler(activation)).await,
            None => {
                yield_now().await;
                Ok(())
            }
        };

        let outcome = {
            let context = self.supervisor_context(&params, prompt, goal_tree);
            let task = params.prompt.to_string_lossy();
            let brain = brain.clone();
            let started = budget.within(move |run_budget| {
                let context = SupervisorContext {
                    run_budget: Some(run_budget),
                    ..context
                };
                start(async move { brain.execute(task, context).await })
            });
            match started {
                Ok(running) => running.await,
                Err(error) => Err(error),
            }
        };
        match outcome {
            Ok(Some(result)) => Ok(SupervisorAdmissionDecision::Supervisor(result)),
            Ok(None) => Ok(DirectWorker(Reason::NotDecomposable)),
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error_string(&error));
                sb_log::get_logger()?.warn(
                    "Supervisor brain failed, falling through to PAOR",
                    Some(meta),
                )?;
                let channel: Rc<dyn IChannelSender> = self.channel.clone();
                let target = SupervisorFallbackTarget {
                    chat_id: params.chat_id.clone(),
                    prompt: params.prompt.clone(),
                    signal: params.signal.clone(),
                    report_update: params.report_update.clone().map(|report| {
                        Rc::new(move |markdown: JsString| {
                            report(markdown).unwrap_or_else(|| Box::pin(std::future::ready(Ok(()))))
                        })
                            as sb_turn::agents::orchestrator_supervisor_fallback::ReportUpdate
                    }),
                };
                let announced = start(async move {
                    announce_supervisor_fallback(channel, target, error)
                        .await
                        .map_err(|e| e.to_string())
                });
                announced.await.map_err(AgentError::other)?;
                Ok(DirectWorker(Reason::SupervisorError))
            }
        }
    }

    fn supervisor_context(
        self: &Rc<Self>,
        params: &SupervisorAdmissionRequest,
        prompt: JsString,
        goal_tree: Option<GoalTree>,
    ) -> SupervisorContext {
        let this = self.clone();
        let record: RecordProviderUsage = Rc::new(move |provider, usage, on_usage, model| {
            // The original's sink would throw into the served call; a sink answers nothing here.
            let _ = this.record_provider_usage(provider, usage, on_usage.as_ref(), model);
        });
        let on_usage = params.on_usage.clone().map(|sink| {
            Rc::new(move |usage: WorkerUsageEvent| {
                sink(TaskUsageEvent {
                    provider: usage.provider,
                    model: usage.model,
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cache_creation_input_tokens: usage.cache_creation_input_tokens,
                    cache_read_input_tokens: usage.cache_read_input_tokens,
                });
            }) as Rc<dyn Fn(WorkerUsageEvent)>
        });
        SupervisorContext {
            envelope: WorkerExecutionEnvelope {
                chat_id: params.chat_id.clone(),
                channel_type: params.channel_type.clone(),
                conversation_id: params.conversation_id.clone(),
                user_id: params.user_id.clone(),
                task_run_id: params.task_run_id.clone(),
                attachments: params.attachments.clone(),
                user_content: params.user_content.clone(),
                on_usage,
                workspace_lease: params.workspace_lease.clone(),
                workspace_policy: params.workspace_policy,
                node_workspaces: params.node_workspaces,
                ..WorkerExecutionEnvelope::default()
            },
            signal: params.signal.clone(),
            planning_prompt: Some(prompt),
            goal_tree,
            on_goal_decomposed: params.on_goal_decomposed.clone(),
            on_planning_usage: Some(decomposition_usage_sink(record, params.on_usage.clone())),
            report_update: params.report_update.clone(),
            on_liveness: params.on_liveness.clone(),
            run_budget: None,
            node_budget: None,
        }
    }

    pub(crate) fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        let provider_router = self
            .provider_router
            .clone()
            .map(|r| r as Rc<dyn ProviderRouting>);
        #[cfg(any(test, feature = "test-hooks"))]
        let provider_router = self.test_hooks.provider_routing.clone().or(provider_router);
        SupervisorRoutingContext {
            provider_manager: self.provider_manager.clone(),
            provider_router,
            model_intelligence: self.model_intelligence.clone(),
            metrics: self.metrics.clone().map(|m| m as Rc<dyn UsageMetrics>),
            rate_limiter: self
                .rate_limiter
                .clone()
                .map(|l| l as Rc<dyn UsageRateLimiter>),
            task_classifier: Rc::new(
                sb_kernel::agent_core::routing::task_classifier::TaskClassifier,
            ),
            health: self.provider_health.clone(),
        }
    }

    /// A provider pinned by the supervisor takes every role, so that a pinned subtask never
    /// runs on the identity's default.
    pub(crate) fn build_fixed_supervisor_execution_strategy(
        &self,
        prompt: &str,
        identity_key: &str,
        provider_name: &str,
        model_id: Option<&str>,
        provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError> {
        let task = self.task_classifier.classify(prompt);
        let metadata: CatalogAssignmentMetadata = build_catalog_assignment_metadata(
            &self.get_supervisor_routing_context(),
            provider_name,
            model_id,
            identity_key,
            None,
        )?;
        let assignment = |role: SupervisorRole| {
            build_static_supervisor_assignment(
                role,
                provider_name,
                model_id,
                provider.clone(),
                "Supervisor delegated child-worker assignment",
                None::<ExecutionTraceSource>,
                Some(metadata.clone()),
            )
        };
        Ok(SupervisorExecutionStrategy {
            task,
            planner: assignment(SupervisorRole::Planner),
            executor: assignment(SupervisorRole::Executor),
            reviewer: assignment(SupervisorRole::Reviewer),
            synthesizer: assignment(SupervisorRole::Synthesizer),
            uses_multiple_providers: false,
            provider_pinned: true,
        })
    }

    pub(crate) fn build_supervisor_role_prompt(
        &self,
        strategy: &SupervisorExecutionStrategy,
        assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        let text = role_prompt::build_supervisor_role_prompt(
            &self.get_supervisor_routing_context(),
            strategy,
            assignment,
        )?;
        Ok(JsString::from(text.as_str()))
    }
}
