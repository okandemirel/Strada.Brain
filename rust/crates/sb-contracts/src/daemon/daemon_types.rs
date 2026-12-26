//! `daemon/daemon-types.ts`: the daemon's heartbeat, triggers, approval, audit and budget types.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Object;

use crate::str_union::str_union;
use crate::{AppError, LocalFuture};

str_union!(TaskOrigin {
    User = "user",
    Daemon = "daemon",
});

str_union!(TriggerState {
    Active = "active",
    Paused = "paused",
    BackedOff = "backed_off",
    Disabled = "disabled",
});

str_union!(CircuitState {
    Closed = "CLOSED",
    Open = "OPEN",
    HalfOpen = "HALF_OPEN",
});

str_union!(TriggerType {
    Cron = "cron",
    FileWatch = "file-watch",
    Checklist = "checklist",
    Webhook = "webhook",
    Deploy = "deploy",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TriggerMetadata {
    pub name: String,
    pub description: JsString,
    pub r#type: TriggerType,
    pub cooldown_seconds: Option<f64>,
}

/// Key/value state one trigger keeps across daemon restarts.
pub trait TriggerStateStore {
    fn get(&self, key: &str) -> Result<Option<String>, AppError>;
    fn set(&self, key: &str, value: &str) -> Result<(), AppError>;
    fn delete(&self, key: &str) -> Result<(), AppError>;
}

/// The pluggable trigger. Times are a `Date`'s milliseconds. The provided methods are the
/// optional members of the interface.
pub trait ITrigger {
    /// Read at each call: a trigger may rewrite its description when it fires.
    fn metadata(&self) -> TriggerMetadata;
    fn should_fire(&self, now: f64) -> Result<bool, AppError>;
    fn on_fired(&self, now: f64) -> Result<(), AppError>;
    /// `None` when the trigger has no `previewFireDescription`.
    fn preview_fire_description(&self, _now: f64) -> Option<Result<JsString, AppError>> {
        None
    }
    /// The fire did not become work: the submission threw.
    fn on_submit_failed(&self, _now: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn attach_state_store(&self, _store: Rc<dyn TriggerStateStore>) -> Result<(), AppError> {
        Ok(())
    }
    /// `getPendingEvents()` as (path, event), for a file-watch trigger; `None` when the
    /// trigger has no such method.
    fn pending_file_events(&self) -> Option<Vec<(String, String)>> {
        None
    }
    /// `getDueItems()`, for a checklist trigger; `None` when the trigger has no such method.
    fn due_items(&self) -> Option<Vec<ChecklistItem>> {
        None
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError>;
    fn get_state(&self) -> TriggerState;
    /// `None` when the trigger has no `dispose`.
    fn dispose(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        None
    }
}

/// The fields all trigger definitions of HEARTBEAT.md share.
#[derive(Clone, Debug, PartialEq)]
pub struct BaseTriggerDef {
    pub name: String,
    pub action: JsString,
    pub timeout: Option<f64>,
    pub enabled: Option<bool>,
    pub cooldown: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CronTriggerDef {
    pub base: BaseTriggerDef,
    pub cron: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileWatchTriggerDef {
    pub base: BaseTriggerDef,
    pub path: String,
    pub pattern: Option<String>,
    pub debounce: Option<f64>,
    pub recursive: Option<bool>,
    pub ignore: Option<Vec<String>>,
}

str_union!(ChecklistPriority {
    High = "high",
    Medium = "medium",
    Low = "low",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ChecklistItem {
    pub text: JsString,
    pub checked: bool,
    pub priority: ChecklistPriority,
    pub schedule: Option<String>,
    pub multiline_description: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChecklistTriggerDef {
    pub base: BaseTriggerDef,
    pub items: Vec<ChecklistItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebhookTriggerDef {
    pub base: BaseTriggerDef,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HeartbeatTriggerDef {
    Cron(CronTriggerDef),
    FileWatch(FileWatchTriggerDef),
    Checklist(ChecklistTriggerDef),
    Webhook(WebhookTriggerDef),
}

impl HeartbeatTriggerDef {
    /// The `type` that tells the members apart.
    pub fn trigger_type(&self) -> TriggerType {
        match self {
            Self::Cron(_) => TriggerType::Cron,
            Self::FileWatch(_) => TriggerType::FileWatch,
            Self::Checklist(_) => TriggerType::Checklist,
            Self::Webhook(_) => TriggerType::Webhook,
        }
    }
}

str_union!(ApprovalStatus {
    Pending = "pending",
    Approved = "approved",
    Denied = "denied",
    Expired = "expired",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalEntry {
    pub id: String,
    pub tool_name: String,
    pub params: Object,
    pub trigger_name: Option<String>,
    pub status: ApprovalStatus,
    pub created_at: f64,
    pub decided_at: Option<f64>,
    pub decided_by: Option<String>,
    pub expires_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub id: f64,
    pub tool_name: String,
    pub params_summary: Option<JsString>,
    pub decision: String,
    pub decided_by: Option<String>,
    pub trigger_name: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonBudgetUsage {
    pub used_usd: f64,
    pub limit_usd: Option<f64>,
    pub pct: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonStatusSnapshot {
    pub running: bool,
    pub interval_ms: f64,
    pub trigger_count: f64,
    pub last_tick: Option<f64>,
    pub budget_usage: DaemonBudgetUsage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetEntry {
    pub id: f64,
    pub cost_usd: f64,
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    pub timestamp: f64,
}
