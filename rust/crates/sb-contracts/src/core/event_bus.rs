//! `core/event-bus.ts`: the learning events. The event map is [`LearningEvent`]; `IEventEmitter`
//! is `sb_rt::Emit`, and `IEventBus` and `TypedEventBus` are `sb_rt::Bus`.

use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Bus, Event};

use crate::agents::multi::agent_types::{AgentBudgetEvent, AgentLifecycleEvent};
use crate::agents::multi::delegation::delegation_types::{
    DelegationCompletedEvent, DelegationFailedEvent, DelegationStartedEvent,
};
use crate::goals::types::GoalLifecycleEvent;
use crate::learning::chains::chain_types::{RollbackReport, RollbackStepState};
use crate::learning::types::{
    InstinctAgeExpiredEvent, InstinctLifecycleEvent, InstinctMergedEvent, InstinctScopeEvent,
};
use crate::str_union::str_union;

/// A new `TypedEventBus`: a listener that fails is logged at warn at most once a minute for
/// each event, else at debug.
pub fn typed_event_bus<E: Event + 'static>() -> Bus<E> {
    Bus::new(
        |error| {
            let mut meta = Meta::new();
            meta.insert("event", Value::String(error.event.into()));
            meta.insert("error", Value::String(error.message.into()));
            let message = "TypedEventBus: listener error";
            if error.warn {
                let _ = get_logger_safe().warn(message, Some(meta));
            } else {
                let _ = get_logger_safe().debug(message, Some(meta));
            }
        },
        sb_rt::date_now,
    )
}

/// The structured signature of a failure; never tool output.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolErrorDetails {
    pub code: Option<String>,
    pub category: String,
    pub message: JsString,
    pub file: Option<String>,
    pub line: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResultEvent {
    pub session_id: String,
    pub tool_name: String,
    /// An object as a rule; any other value the model sent.
    pub input: Value,
    pub output: JsString,
    pub success: bool,
    pub error_details: Option<ToolErrorDetails>,
    pub retry_count: Option<f64>,
    /// Which run produced this result.
    pub task_run_id: Option<String>,
    pub applied_instinct_ids: Option<Vec<String>>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainDetectedEvent {
    pub chain_name: String,
    pub tool_sequence: Vec<String>,
    pub occurrences: f64,
    pub success_rate: f64,
    pub instinct_id: String,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainStepOutcome {
    /// Carried by the original's records; its declared event type does not name it.
    pub step_id: JsString,
    pub tool: String,
    pub success: bool,
    pub duration_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainExecutionEvent {
    pub chain_name: String,
    pub success: bool,
    pub step_results: Vec<ChainStepOutcome>,
    pub total_duration_ms: f64,
    pub timestamp: f64,
    pub parallel_branches: Option<f64>,
    pub cancelled_steps: Option<Vec<JsString>>,
    pub rollback_report: Option<RollbackReport>,
    pub forward_recovery: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainInvalidatedEvent {
    pub chain_name: String,
    pub reason: JsString,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainCompensationResult {
    pub step_id: JsString,
    pub tool: JsString,
    pub success: bool,
    pub duration_ms: f64,
    pub state: RollbackStepState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainRollbackEvent {
    pub chain_name: String,
    pub failed_step: JsString,
    pub compensation_results: Vec<ChainCompensationResult>,
    pub total_duration_ms: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainValidatedEvent {
    pub chain_name: String,
    pub validation_count: f64,
    pub resulting_confidence: f64,
    pub deprecated: bool,
    pub timestamp: f64,
}

str_union!(ReRetrievalReason {
    Periodic = "periodic",
    TopicShift = "topic_shift",
});

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryReRetrievedEvent {
    pub session_id: String,
    pub reason: ReRetrievalReason,
    pub new_memory_count: f64,
    pub new_rag_count: f64,
    pub new_insight_count: f64,
    pub duration_ms: f64,
    pub retrieval_number: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryTopicShiftedEvent {
    pub session_id: String,
    pub cosine_distance: f64,
    pub threshold: f64,
    pub previous_topic: JsString,
    pub current_topic: JsString,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalRedecomposedEvent {
    pub root_id: String,
    pub node_id: String,
    pub task: JsString,
    pub new_node_count: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalRetryEvent {
    pub root_id: String,
    pub node_id: String,
    pub task: JsString,
    pub attempt: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationStartedEvent {
    pub timestamp: f64,
    pub agent_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationCompletedEvent {
    pub processed: f64,
    pub clusters_found: f64,
    pub cost_usd: f64,
    pub timestamp: f64,
    pub agent_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationInterruptedEvent {
    pub processed: f64,
    pub remaining: f64,
    pub timestamp: f64,
    pub agent_id: Option<String>,
}

str_union!(FeedbackReactionType {
    ThumbsUp = "thumbs_up",
    ThumbsDown = "thumbs_down",
});

str_union!(FeedbackSource {
    Reaction = "reaction",
    Button = "button",
});

#[derive(Clone, Debug, PartialEq)]
pub struct WarnedRule {
    pub instinct_id: String,
    pub tool_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedbackReactionEvent {
    pub r#type: FeedbackReactionType,
    pub instinct_ids: Vec<String>,
    pub user_id: Option<String>,
    pub source: FeedbackSource,
    pub channel: String,
    pub timestamp: f64,
    /// The run that produced the reacted-to response.
    pub run_id: Option<String>,
    /// Who sent the message that run answered.
    pub requester_user_id: Option<String>,
    /// The warn-tier rules the response's footer named.
    pub warned_rules: Option<Vec<WarnedRule>>,
}

/// `LearningEventMap`: an event with its payload.
#[derive(Clone)]
pub enum LearningEvent {
    ToolResult(ToolResultEvent),
    FeedbackReaction(FeedbackReactionEvent),
    InstinctCoolingStarted(Box<InstinctLifecycleEvent>),
    InstinctDeprecated(Box<InstinctLifecycleEvent>),
    InstinctPromoted(Box<InstinctLifecycleEvent>),
    InstinctQuarantined(Box<InstinctLifecycleEvent>),
    GoalStatusChanged(GoalLifecycleEvent),
    ChainDetected(ChainDetectedEvent),
    ChainExecuted(ChainExecutionEvent),
    ChainInvalidated(ChainInvalidatedEvent),
    ChainRollback(ChainRollbackEvent),
    ChainValidated(ChainValidatedEvent),
    InstinctScopePromoted(Box<InstinctScopeEvent>),
    InstinctMerged(Box<InstinctMergedEvent>),
    InstinctAgeExpired(InstinctAgeExpiredEvent),
    GoalRedecomposed(GoalRedecomposedEvent),
    GoalRetry(GoalRetryEvent),
    MemoryReRetrieved(MemoryReRetrievedEvent),
    MemoryTopicShifted(MemoryTopicShiftedEvent),
    AgentCreated(AgentLifecycleEvent),
    AgentStarted(AgentLifecycleEvent),
    AgentStopped(AgentLifecycleEvent),
    AgentBudgetExceeded(AgentBudgetEvent),
    AgentEvicted(AgentLifecycleEvent),
    DelegationStarted(DelegationStartedEvent),
    DelegationCompleted(DelegationCompletedEvent),
    DelegationFailed(DelegationFailedEvent),
    ConsolidationStarted(ConsolidationStartedEvent),
    ConsolidationCompleted(ConsolidationCompletedEvent),
    ConsolidationInterrupted(ConsolidationInterruptedEvent),
}

impl Event for LearningEvent {
    fn name(&self) -> &'static str {
        match self {
            Self::ToolResult(_) => "tool:result",
            Self::FeedbackReaction(_) => "feedback:reaction",
            Self::InstinctCoolingStarted(_) => "instinct:cooling-started",
            Self::InstinctDeprecated(_) => "instinct:deprecated",
            Self::InstinctPromoted(_) => "instinct:promoted",
            Self::InstinctQuarantined(_) => "instinct:quarantined",
            Self::GoalStatusChanged(_) => "goal:status-changed",
            Self::ChainDetected(_) => "chain:detected",
            Self::ChainExecuted(_) => "chain:executed",
            Self::ChainInvalidated(_) => "chain:invalidated",
            Self::ChainRollback(_) => "chain:rollback",
            Self::ChainValidated(_) => "chain:validated",
            Self::InstinctScopePromoted(_) => "instinct:scope_promoted",
            Self::InstinctMerged(_) => "instinct:merged",
            Self::InstinctAgeExpired(_) => "instinct:age_expired",
            Self::GoalRedecomposed(_) => "goal:redecomposed",
            Self::GoalRetry(_) => "goal:retry",
            Self::MemoryReRetrieved(_) => "memory:re_retrieved",
            Self::MemoryTopicShifted(_) => "memory:topic_shifted",
            Self::AgentCreated(_) => "agent:created",
            Self::AgentStarted(_) => "agent:started",
            Self::AgentStopped(_) => "agent:stopped",
            Self::AgentBudgetExceeded(_) => "agent:budget_exceeded",
            Self::AgentEvicted(_) => "agent:evicted",
            Self::DelegationStarted(_) => "delegation:started",
            Self::DelegationCompleted(_) => "delegation:completed",
            Self::DelegationFailed(_) => "delegation:failed",
            Self::ConsolidationStarted(_) => "consolidation:started",
            Self::ConsolidationCompleted(_) => "consolidation:completed",
            Self::ConsolidationInterrupted(_) => "consolidation:interrupted",
        }
    }
}
