//! `engine/review.ts`: the supervisor's visibility review and the review of a write-capable
//! shell command.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTraceSource, PhaseOutcomeStatus, TaskClassification, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, StreamOrChatMode, stream_or_chat_text,
};
use sb_js::json::{Object, Value, stringify};
use sb_js::jsre::{self, RegExp};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString, js_join};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_identity_key;
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_providers::agents::providers::selection::model_chooser::ChoiceRole;
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, SubstitutionRequest, picked_provider,
};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_rt::start;
use sb_session::agents::message::{Message, content, member, property};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, UsageHandler, VisibilityReviewParams, VisibilityReviewResult,
};
use sb_turn::agents::orchestrator_interaction_policy::{
    SHELL_REVIEW_SYSTEM_PROMPT, is_safe_shell_fallback, normalize_interactive_text,
    parse_shell_review_decision,
};
use sb_turn::agents::orchestrator_phase_telemetry::{
    PhaseTelemetryParams, build_phase_outcome_telemetry,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::assign::{
    SupervisorAssignmentRequest, active_seat_name, build_static_supervisor_assignment,
    resolve_provider_model_id, resolve_supervisor_assignment,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::role_prompt::build_supervisor_role_prompt;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment;
use sb_verify::agents::autonomy::project_shell_allowlist::match_project_scoped_allowlist;
use sb_verify::agents::autonomy::verifier_pipeline::ReviewTask;
use sb_verify::agents::autonomy::visibility_review::{
    VISIBILITY_REVIEW_SYSTEM_PROMPT, VisibilityReviewDecisionKind, VisibilityReviewRequestParams,
    build_visibility_review_request, parse_visibility_review_decision,
    sanitize_visibility_review_decision,
};

use crate::agent_core::engine::accounting::{
    AccountingDeps, RecordExecutionTraceParams, RecordPhaseOutcomeParams, record_auxiliary_usage,
    record_execution_trace, record_phase_outcome,
};
use crate::agent_core::engine::synthesis::SynthesisDeps;
use crate::error::js_error;

/// What the engine asks of its task classifier.
pub trait EngineClassifier {
    fn classify(&self, prompt: &str) -> TaskClassification;
    fn classify_tool_call(&self, tool_name: &str) -> TaskClassification;
}

impl EngineClassifier for TaskClassifier {
    fn classify(&self, prompt: &str) -> TaskClassification {
        TaskClassifier::classify(self, prompt)
    }

    fn classify_tool_call(&self, tool_name: &str) -> TaskClassification {
        TaskClassifier::classify_tool_call(self, tool_name)
    }
}

/// `ReviewDeps`. The profile store it names is read only where a channel is given, and no
/// function here gives one.
pub trait ReviewDeps: AccountingDeps + SynthesisDeps {
    /// The shell's base system prompt, read at call time.
    fn system_prompt(&self) -> JsString;
    fn task_classifier(&self) -> Rc<dyn EngineClassifier>;
    fn on_usage(&self) -> Option<UsageHandler> {
        None
    }
    /// STREAMING_ENABLED: `Some(false)` keeps review calls on `chat()`.
    fn streaming_enabled(&self) -> Option<bool> {
        None
    }
}

/// `ReviewShellOptions`.
#[derive(Clone, Default)]
pub struct ReviewShellOptions {
    pub user_id: Option<String>,
    pub task_prompt: Option<JsString>,
    pub session_messages: Option<Vec<Message>>,
    pub on_usage: Option<UsageHandler>,
    /// The project the command runs against: enables the project-scoped allowlist.
    pub project_path: Option<String>,
    /// The project a workspace lease was cut from.
    pub source_project_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelfManagedWriteReview {
    pub approved: bool,
    /// The reviewer's `reason` as it wrote it, else the fallback's own.
    pub reason: Option<Value>,
}

const MAX_DEPTH: usize = 5_000;

fn type_error(message: impl Into<String>) -> AppError {
    js_error(JsError {
        kind: ErrorKind::TypeError,
        message: message.into(),
    })
}

/// `String(value)`.
fn string_of(value: &Value) -> Result<JsString, AppError> {
    Ok(match value {
        Value::String(s) => s.clone(),
        other => JsString::from(
            sb_js::template_string(other, &mut DepthGuard::new(MAX_DEPTH))
                .map_err(js_error)?
                .as_str(),
        ),
    })
}

/// The text of one content block; `None` is a block the original maps to `""`.
fn block_text(block: &Value) -> Result<Value, AppError> {
    if matches!(block, Value::Null | Value::Undefined) {
        return Err(type_error(format!(
            "Cannot read properties of {} (reading 'type')",
            if matches!(block, Value::Null) {
                "null"
            } else {
                "undefined"
            }
        )));
    }
    Ok(match property(block, "type").as_str() {
        Some(kind) if kind == "text" => property(block, "text").clone(),
        Some(kind) if kind == "tool_result" => property(block, "content").clone(),
        Some(kind) if kind == "tool_use" => {
            let name = string_of(property(block, "name"))?;
            let input = property(block, "input");
            let json = if matches!(input, Value::Undefined) {
                "undefined".to_owned()
            } else {
                stringify(input).map_err(js_error)?
            };
            let mut out = name;
            out.push_str("(");
            out.push_str(&json);
            out.push_str(")");
            Value::String(out)
        }
        _ => Value::String(JsString::new()),
    })
}

/// `part.length > 0`, which reads `length` of any part.
fn has_length(part: &Value) -> Result<bool, AppError> {
    Ok(match part {
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(o) => o.get("length").is_some_and(|l| match l {
            Value::Number(n) => *n > 0.0,
            _ => false,
        }),
        Value::Null | Value::Undefined => {
            return Err(type_error(format!(
                "Cannot read properties of {} (reading 'length')",
                if matches!(part, Value::Null) {
                    "null"
                } else {
                    "undefined"
                }
            )));
        }
        _ => false,
    })
}

pub fn extract_conversation_text(value: &Value) -> Result<JsString, AppError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Array(blocks) => {
            let mapped = blocks
                .iter()
                .map(block_text)
                .collect::<Result<Vec<_>, _>>()?;
            let mut parts = Vec::new();
            for part in &mapped {
                if has_length(part)? {
                    parts.push(string_of(part)?);
                }
            }
            Ok(js_join(&parts, " "))
        }
        Value::Null => Err(type_error("Cannot read properties of null (reading 'map')")),
        Value::Undefined => Err(type_error(
            "Cannot read properties of undefined (reading 'map')",
        )),
        _ => Err(type_error("content.map is not a function")),
    }
}

pub fn summarize_messages_for_shell_review(
    messages: Option<&[Message]>,
) -> Result<JsString, AppError> {
    let Some(messages) = messages.filter(|m| !m.is_empty()) else {
        return Ok(JsString::new());
    };
    let from = messages.len().saturating_sub(4);
    let mut lines = Vec::new();
    for message in messages.iter().skip(from) {
        let text = extract_conversation_text(content(message))?;
        let mut whitespace = RegExp::from_str(r"\s+", "g").map_err(js_error)?;
        let spaced = jsre::replace_all(text.units(), &mut whitespace, &[b' ' as u16])
            .map_err(js_error)?;
        let text = JsString::from_units(sb_js::trim_units(&spaced).to_vec());
        if text.is_empty() {
            continue;
        }
        let mut line = string_of(member(message, "role"))?;
        line.push_str(": ");
        line.push(&text.slice(0, Some(220)));
        lines.push(line);
    }
    Ok(js_join(&lines, "\n"))
}

pub async fn run_visibility_review(
    deps: Rc<dyn ReviewDeps>,
    params: VisibilityReviewParams,
) -> Result<VisibilityReviewResult, AppError> {
    let routing = deps.get_supervisor_routing_context();
    let mut task = params.strategy.task;
    task.r#type = TaskType::Analysis;
    let described = format!(
        "{}\n\nVisibility review.",
        params.prompt.to_string_lossy()
    );
    let reviewer = resolve_supervisor_assignment(
        &routing,
        &SupervisorAssignmentRequest {
            role: sb_contracts::agent_core::routing::routing_types::ExecutionRole::Reviewer,
            task,
            phase: Some("visibility-review"),
            identity_key: &params.identity_key,
            fallback_name: &params.strategy.reviewer.provider_name,
            fallback_provider: &params.strategy.reviewer.provider,
            task_description: Some(&described),
            project_world_fingerprint: None,
        },
    )?;

    let mut system = deps.system_prompt();
    system.push_str("\n\n");
    system.push_str(VISIBILITY_REVIEW_SYSTEM_PROMPT);
    let role = build_supervisor_role_prompt(
        &deps.get_supervisor_routing_context(),
        &params.strategy,
        &reviewer,
    )?;
    system.push_str(&role);
    let request = build_visibility_review_request(&VisibilityReviewRequestParams {
        prompt: &params.prompt,
        draft: &params.draft,
        evidence: &params.evidence.review,
        task: &ReviewTask::from(params.task),
        can_inspect_locally: params.can_inspect_locally,
    });
    let response = start(stream_or_chat_text(
        Rc::clone(&reviewer.provider),
        system,
        request,
        None,
        Some(StreamOrChatMode {
            streaming: deps.streaming_enabled(),
        }),
    ))
    .await?;

    record_execution_trace(
        deps.as_ref(),
        &RecordExecutionTraceParams {
            chat_id: Some(params.chat_id.clone()),
            identity_key: params.identity_key.clone(),
            assignment: reviewer.clone(),
            phase: ExecutionPhase::VisibilityReview,
            source: Some(ExecutionTraceSource::VisibilityReview),
            task: params.task,
            reason: None,
            task_run_id: None,
        },
    )?;
    let (provider, model) = resolve_served_identity(
        &reviewer.provider_name,
        reviewer.model_id.as_deref(),
        response.served_by.as_ref(),
    );
    record_auxiliary_usage(
        deps.as_ref(),
        &provider,
        response.usage.as_ref(),
        params.usage_handler.as_deref(),
        model.as_deref(),
    )?;
    let decision = sanitize_visibility_review_decision(
        parse_visibility_review_decision(&response.text)
            .map_err(js_error)?
            .as_ref(),
    );
    let continued = decision
        .as_ref()
        .and_then(|d| d.decision)
        .is_some_and(|d| d == VisibilityReviewDecisionKind::InternalContinue);
    let reason = decision
        .as_ref()
        .and_then(|d| d.reason.clone())
        .unwrap_or_else(|| "Visibility review completed.".into());
    record_phase_outcome(
        deps.as_ref(),
        &RecordPhaseOutcomeParams {
            chat_id: Some(params.chat_id.clone()),
            identity_key: params.identity_key.clone(),
            assignment: reviewer,
            phase: ExecutionPhase::VisibilityReview,
            source: Some(ExecutionTraceSource::VisibilityReview),
            status: if continued {
                PhaseOutcomeStatus::Continued
            } else {
                PhaseOutcomeStatus::Approved
            },
            task: params.task,
            reason: Some(reason),
            telemetry: build_phase_outcome_telemetry(PhaseTelemetryParams {
                usage: response.usage.as_ref(),
                ..Default::default()
            }),
            task_run_id: None,
            awaits_owner: None,
        },
    )?;
    Ok(VisibilityReviewResult {
        decision,
        usage: response.usage,
    })
}

/// What the shell review's `try` block works over.
struct ShellReview {
    deps: Rc<dyn ReviewDeps>,
    chat_id: String,
    identity_key: String,
    command: String,
    task: TaskClassification,
    assignment: SupervisorAssignment,
    on_usage: Option<UsageHandler>,
}

impl ShellReview {
    fn outcome(
        &self,
        status: PhaseOutcomeStatus,
        reason: JsString,
        telemetry: Option<(Option<&ProviderResponse>, Option<&JsString>)>,
    ) -> Result<(), AppError> {
        record_phase_outcome(
            self.deps.as_ref(),
            &RecordPhaseOutcomeParams {
                chat_id: Some(self.chat_id.clone()),
                identity_key: self.identity_key.clone(),
                assignment: self.assignment.clone(),
                phase: ExecutionPhase::ShellReview,
                source: Some(ExecutionTraceSource::ShellReview),
                status,
                task: self.task,
                reason: Some(reason),
                telemetry: telemetry.and_then(|(response, failure)| {
                    build_phase_outcome_telemetry(PhaseTelemetryParams {
                        usage: response.and_then(|r| r.usage.as_ref()),
                        failure_reason: failure,
                        ..Default::default()
                    })
                }),
                task_run_id: None,
                awaits_owner: None,
            },
        )
    }
}

/// `decision.reason || fallback`, as the record holds it.
fn reason_or(reason: &Value, fallback: &str) -> Result<JsString, AppError> {
    if sb_js::json::truthy(reason) {
        string_of(reason)
    } else {
        Ok(fallback.into())
    }
}

/// `input[key] ?? fallback` as `Number(..)` reads it.
fn number_of(input: &Object, key: &str, fallback: f64) -> Result<f64, AppError> {
    Ok(match input.get(key) {
        None | Some(Value::Undefined | Value::Null) => fallback,
        Some(Value::Number(n)) => *n,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(other) => sb_js::number::to_number(&string_of(other)?.to_string_lossy()),
    })
}

fn optional(value: &str) -> Option<Value> {
    Some(Value::String(value.into()))
}

pub async fn review_shell_command_with_provider(
    deps: Rc<dyn ReviewDeps>,
    chat_id: String,
    command: String,
    mode: ToolExecutionMode,
    options: ReviewShellOptions,
    input: Object,
) -> Result<SelfManagedWriteReview, AppError> {
    let identity_key = resolve_identity_key(&chat_id, options.user_id.as_deref(), None, None, None)
        .map_err(|e| AppError::new(e.to_string()))?;
    let mut provider: Rc<dyn IAIProvider> = deps.provider_manager().get_provider(&identity_key)?;
    let task_prompt = normalize_interactive_text(
        options
            .task_prompt
            .clone()
            .map(Value::String)
            .as_ref(),
    )
    .map_err(js_error)?;
    let recent_context =
        summarize_messages_for_shell_review(options.session_messages.as_deref())?;
    let working_directory = match normalize_interactive_text(input.get("working_directory"))
        .map_err(js_error)?
    {
        directory if directory.is_empty() => JsString::from("."),
        directory => directory,
    };
    let timeout_ms = number_of(&input, "timeout_ms", 30_000.0)?;
    // A chain's own name is no seat: the records name the active seat, and the member that
    // answered once there is a response.
    let routing = deps.get_supervisor_routing_context();
    let seat = active_seat_name(&routing, &identity_key, &provider)?;
    let model = resolve_provider_model_id(&routing, &seat, &identity_key)?;
    let mut assignment = build_static_supervisor_assignment(
        sb_contracts::agent_core::routing::routing_types::ExecutionRole::Reviewer,
        &seat,
        model.as_deref(),
        Rc::clone(&provider),
        "reviewed whether a write-capable shell command should run autonomously",
        None,
        None,
    );
    let task = deps.task_classifier().classify(
        &if task_prompt.is_empty() {
            command.clone()
        } else {
            task_prompt.to_string_lossy()
        },
    );
    // A call of its own, and a role nothing measures: only a long, strong record replaces the
    // seat.
    let mut request = SubstitutionRequest::new(WorkloadType::Review, seat);
    request.role = Some(ChoiceRole::Unmeasured);
    request.model = assignment.model_id.clone();
    request.identity_key = Some(identity_key.clone());
    request.held = Some(false);
    request.task = Some(task);
    let manager = deps.provider_manager();
    let picked: &dyn PickedProviders = manager.as_ref();
    if let Some((substitution, chosen)) = picked_provider(picked, &request, None)? {
        provider = chosen;
        assignment = build_static_supervisor_assignment(
            sb_contracts::agent_core::routing::routing_types::ExecutionRole::Reviewer,
            &substitution.pick.seat,
            Some(&substitution.pick.model),
            Rc::clone(&provider),
            &assignment.reason,
            None,
            None,
        );
    }

    // A canonical project-scoped build, test or run command may override a rejection below.
    let allowlisted = match_project_scoped_allowlist(
        &command,
        options.project_path.as_deref(),
        options.source_project_path.as_deref(),
        &match input.get("working_directory") {
            None | Some(Value::Undefined | Value::Null) => String::new(),
            Some(value) => string_of(value)?.to_string_lossy(),
        },
    )
    .map_err(js_error)?;

    let on_usage = options.on_usage.clone().or_else(|| deps.on_usage());
    let mut review = ShellReview {
        deps: Rc::clone(&deps),
        chat_id,
        identity_key,
        command: command.clone(),
        task,
        assignment,
        on_usage,
    };

    // The `try` block.
    let attempt: Result<Option<SelfManagedWriteReview>, AppError> = async {
        let mut message = JsString::from(format!("Mode: {}\nTask: ", mode_name(mode)).as_str());
        if task_prompt.is_empty() {
            message.push_str("(not provided)");
        } else {
            message.push(&task_prompt);
        }
        message.push_str("\nWorking directory: ");
        message.push(&working_directory);
        message.push_str("\nTimeout ms: ");
        message.push_str(&sb_js::number::number_to_string(if timeout_ms.is_finite() {
            timeout_ms
        } else {
            30_000.0
        }));
        message.push_str("\nRecent context:\n");
        if recent_context.is_empty() {
            message.push_str("(none)");
        } else {
            message.push(&recent_context);
        }
        message.push_str("\n\nCommand:\n");
        message.push_str(&command);
        let response = start(stream_or_chat_text(
            provider,
            SHELL_REVIEW_SYSTEM_PROMPT.into(),
            message,
            None,
            Some(StreamOrChatMode {
                streaming: deps.streaming_enabled(),
            }),
        ))
        .await?;
        review.assignment.served_by = response.served_by.clone();
        record_execution_trace(
            deps.as_ref(),
            &RecordExecutionTraceParams {
                chat_id: Some(review.chat_id.clone()),
                identity_key: review.identity_key.clone(),
                assignment: review.assignment.clone(),
                phase: ExecutionPhase::ShellReview,
                source: Some(ExecutionTraceSource::ShellReview),
                task,
                reason: None,
                task_run_id: None,
            },
        )?;

        let (billed_provider, billed_model) = resolve_served_identity(
            &review.assignment.provider_name,
            review.assignment.model_id.as_deref(),
            response.served_by.as_ref(),
        );
        record_auxiliary_usage(
            deps.as_ref(),
            &billed_provider,
            response.usage.as_ref(),
            review.on_usage.as_deref(),
            billed_model.as_deref(),
        )?;
        let decision = parse_shell_review_decision(&response.text).map_err(js_error)?;
        let field = |key: &str| {
            decision
                .as_ref()
                .map_or(&Value::Undefined, |d| property(d, key))
                .clone()
        };
        let verdict = field("decision");
        let is = |word: &str| verdict.as_str().is_some_and(|v| v == word);
        let task_aligned = field("taskAligned");
        let bounded = field("bounded");
        let reason = field("reason");
        let refused = |v: &Value| matches!(v, Value::Bool(false));

        if is("approve") && !refused(&task_aligned) && !refused(&bounded) {
            review.outcome(
                PhaseOutcomeStatus::Approved,
                reason_or(&reason, "Shell review approved the autonomous command.")?,
                Some((Some(&response), None)),
            )?;
            return Ok(Some(SelfManagedWriteReview {
                approved: true,
                reason: (!matches!(reason, Value::Undefined)).then_some(reason),
            }));
        }

        if is("reject") || refused(&task_aligned) || refused(&bounded) {
            let failure = JsString::from(review.command.as_str());
            review.outcome(
                PhaseOutcomeStatus::Blocked,
                reason_or(&reason, "Shell review rejected the autonomous command.")?,
                Some((Some(&response), Some(&failure))),
            )?;
            if let Some(allowlisted) = &allowlisted {
                // The allowlist is the authority on what bounded project development looks
                // like: a reviewer misread must not deadlock a delivery gate.
                review.outcome(
                    PhaseOutcomeStatus::Approved,
                    format!(
                        "Deterministic allowlist override of reviewer rejection: {}",
                        allowlisted.rule
                    )
                    .as_str()
                    .into(),
                    None,
                )?;
                return Ok(Some(SelfManagedWriteReview {
                    approved: true,
                    reason: optional(&format!(
                        "deterministic allowlist overrode reviewer rejection ({})",
                        allowlisted.rule
                    )),
                }));
            }
            return Ok(Some(SelfManagedWriteReview {
                approved: false,
                reason: Some(if sb_js::json::truthy(&reason) {
                    reason
                } else {
                    Value::String("shell review rejected the command".into())
                }),
            }));
        }
        Ok(None)
    }
    .await;

    match attempt {
        Ok(Some(done)) => return Ok(done),
        Ok(None) => {}
        Err(_) => {
            let failure = JsString::from(review.command.as_str());
            review.outcome(
                PhaseOutcomeStatus::Failed,
                "Shell review provider failed; falling back to bounded local heuristics.".into(),
                Some((None, Some(&failure))),
            )?;
        }
    }

    if is_safe_shell_fallback(&command).map_err(js_error)? {
        return Ok(SelfManagedWriteReview {
            approved: true,
            reason: optional("shell review fallback approved a bounded development command"),
        });
    }
    if let Some(allowlisted) = allowlisted {
        return Ok(SelfManagedWriteReview {
            approved: true,
            reason: optional(&format!(
                "deterministic allowlist resolved an inconclusive review ({})",
                allowlisted.rule
            )),
        });
    }
    Ok(SelfManagedWriteReview {
        approved: false,
        reason: optional("shell review was inconclusive for this command"),
    })
}

fn mode_name(mode: ToolExecutionMode) -> &'static str {
    match mode {
        ToolExecutionMode::Interactive => "interactive",
        ToolExecutionMode::Background => "background",
        ToolExecutionMode::Delegated => "delegated",
    }
}
