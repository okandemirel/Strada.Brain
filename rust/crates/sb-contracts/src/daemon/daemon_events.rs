//! `daemon/daemon-events.ts`: the daemon's events. The event map is [`DaemonEvent`]; its bus is
//! `sb_rt::Bus<DaemonEvent>`.

use sb_js::JsString;
use sb_rt::Event;

use crate::config::subsystem_config_types::UrgencyLevel;
use crate::daemon::daemon_types::{ApprovalStatus, CircuitState};
use crate::goals::types::GoalStatus;
use crate::str_union::str_union;

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonTickEvent {
    pub timestamp: f64,
    pub trigger_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TriggerFiredEvent {
    pub trigger_name: String,
    /// Absent for approval-only triggers (deploy).
    pub task_id: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TriggerFailedEvent {
    pub trigger_name: String,
    pub error: JsString,
    pub circuit_state: CircuitState,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetWarningEvent {
    pub used_usd: f64,
    pub limit_usd: f64,
    pub pct: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetExceededEvent {
    pub source: Option<String>,
    pub used_usd: f64,
    pub limit_usd: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedBudgetWarningEvent {
    pub source: String,
    pub pct: f64,
    pub used_usd: f64,
    pub limit_usd: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedBudgetExceededEvent {
    pub source: String,
    pub pct: f64,
    pub used_usd: f64,
    pub limit_usd: f64,
    pub is_global: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetSubExceededEvent {
    pub source: String,
    pub source_id: Option<String>,
    pub used_usd: f64,
    pub limit_usd: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetConfigSummary {
    pub daily_limit_usd: f64,
    pub monthly_limit_usd: f64,
    pub warn_pct: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetConfigUpdatedEvent {
    pub config: BudgetConfigSummary,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalRequestedEvent {
    pub approval_id: String,
    pub tool_name: String,
    pub trigger_name: Option<String>,
    pub urgency: Option<UrgencyLevel>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalDecidedEvent {
    pub approval_id: String,
    pub decision: ApprovalStatus,
    pub decided_by: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileChangeEvent {
    pub trigger_name: String,
    pub paths: Vec<String>,
    pub event_types: Vec<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChecklistDueItem {
    pub text: JsString,
    pub priority: String,
    /// The event carries the whole checklist item; its declared type names only the two above.
    pub checked: bool,
    pub schedule: Option<String>,
    pub multiline_description: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChecklistDueEvent {
    pub trigger_name: String,
    pub items: Vec<ChecklistDueItem>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebhookReceivedEvent {
    pub trigger_name: String,
    pub action: JsString,
    pub source: Option<JsString>,
    pub timestamp: f64,
}

str_union!(DeduplicationReason {
    Cooldown = "cooldown",
    ContentDuplicate = "content_duplicate",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TriggerDeduplicatedEvent {
    pub trigger_name: String,
    pub reason: DeduplicationReason,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalStartedEvent {
    pub root_id: String,
    pub task_description: JsString,
    pub conversation_id: Option<String>,
    pub node_count: f64,
    pub estimated_minutes: Option<f64>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalWaveCompleteEvent {
    pub root_id: String,
    pub wave_index: f64,
    pub completed_count: f64,
    pub total_count: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalNodeCompleteEvent {
    pub root_id: String,
    pub node_id: String,
    pub task: JsString,
    pub status: GoalStatus,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalFailedEvent {
    pub root_id: String,
    pub error: JsString,
    pub failure_count: f64,
    pub timestamp: f64,
    pub chat_id: Option<String>,
    pub channel_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalCompleteEvent {
    pub root_id: String,
    pub task_description: JsString,
    pub duration_ms: f64,
    pub success_count: f64,
    pub failure_count: f64,
    pub timestamp: f64,
    pub chat_id: Option<String>,
    pub channel_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DigestSentEvent {
    pub channel_type: String,
    pub section_count: f64,
    pub truncated: bool,
    /// False when the send threw or no chat was bound.
    pub delivered: bool,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationRoutedEvent {
    pub urgency: String,
    pub title: JsString,
    pub delivered_to: Vec<String>,
    pub buffered: bool,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonMaintenanceEvent {
    pub r#type: String,
    pub count: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployProposedEvent {
    pub proposal_id: String,
    pub agent_id: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployApprovedEvent {
    pub proposal_id: String,
    pub approved_by: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployStartedEvent {
    pub proposal_id: String,
    pub script_path: String,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployCompletedEvent {
    pub proposal_id: String,
    pub duration_ms: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployFailedEvent {
    pub proposal_id: String,
    pub error: JsString,
    pub timestamp: f64,
}

/// `DaemonEventMap`: an event of the daemon with its payload.
#[derive(Clone, Debug, PartialEq)]
pub enum DaemonEvent {
    DaemonTick(DaemonTickEvent),
    DaemonTriggerFired(TriggerFiredEvent),
    DaemonTriggerFailed(TriggerFailedEvent),
    DaemonBudgetWarning(BudgetWarningEvent),
    DaemonBudgetExceeded(BudgetExceededEvent),
    DaemonApprovalRequested(ApprovalRequestedEvent),
    DaemonApprovalDecided(ApprovalDecidedEvent),
    DaemonFileChange(FileChangeEvent),
    DaemonChecklistDue(ChecklistDueEvent),
    DaemonWebhookReceived(WebhookReceivedEvent),
    DaemonTriggerDeduplicated(TriggerDeduplicatedEvent),
    GoalStarted(GoalStartedEvent),
    GoalWaveComplete(GoalWaveCompleteEvent),
    GoalNodeComplete(GoalNodeCompleteEvent),
    GoalFailed(GoalFailedEvent),
    GoalComplete(GoalCompleteEvent),
    DaemonDigestSent(DigestSentEvent),
    DaemonNotificationRouted(NotificationRoutedEvent),
    DaemonMaintenance(DaemonMaintenanceEvent),
    DeployProposed(DeployProposedEvent),
    DeployApproved(DeployApprovedEvent),
    DeployStarted(DeployStartedEvent),
    DeployCompleted(DeployCompletedEvent),
    DeployFailed(DeployFailedEvent),
    BudgetWarning(UnifiedBudgetWarningEvent),
    BudgetExceeded(UnifiedBudgetExceededEvent),
    BudgetSubExceeded(BudgetSubExceededEvent),
    BudgetConfigUpdated(BudgetConfigUpdatedEvent),
}

impl Event for DaemonEvent {
    fn name(&self) -> &'static str {
        match self {
            Self::DaemonTick(_) => "daemon:tick",
            Self::DaemonTriggerFired(_) => "daemon:trigger_fired",
            Self::DaemonTriggerFailed(_) => "daemon:trigger_failed",
            Self::DaemonBudgetWarning(_) => "daemon:budget_warning",
            Self::DaemonBudgetExceeded(_) => "daemon:budget_exceeded",
            Self::DaemonApprovalRequested(_) => "daemon:approval_requested",
            Self::DaemonApprovalDecided(_) => "daemon:approval_decided",
            Self::DaemonFileChange(_) => "daemon:file_change",
            Self::DaemonChecklistDue(_) => "daemon:checklist_due",
            Self::DaemonWebhookReceived(_) => "daemon:webhook_received",
            Self::DaemonTriggerDeduplicated(_) => "daemon:trigger_deduplicated",
            Self::GoalStarted(_) => "goal:started",
            Self::GoalWaveComplete(_) => "goal:wave_complete",
            Self::GoalNodeComplete(_) => "goal:node_complete",
            Self::GoalFailed(_) => "goal:failed",
            Self::GoalComplete(_) => "goal:complete",
            Self::DaemonDigestSent(_) => "daemon:digest_sent",
            Self::DaemonNotificationRouted(_) => "daemon:notification_routed",
            Self::DaemonMaintenance(_) => "daemon:maintenance",
            Self::DeployProposed(_) => "deploy:proposed",
            Self::DeployApproved(_) => "deploy:approved",
            Self::DeployStarted(_) => "deploy:started",
            Self::DeployCompleted(_) => "deploy:completed",
            Self::DeployFailed(_) => "deploy:failed",
            Self::BudgetWarning(_) => "budget:warning",
            Self::BudgetExceeded(_) => "budget:exceeded",
            Self::BudgetSubExceeded(_) => "budget:sub_exceeded",
            Self::BudgetConfigUpdated(_) => "budget:config_updated",
        }
    }
}
