//! `daemon/reporting/notification-types.ts`: urgency, notification payloads and history rows.

use sb_js::JsString;

use crate::str_union::str_union;

pub use crate::config::subsystem_config_types::UrgencyLevel;

/// The priority of each level, silent = 0 to critical = 4.
pub const URGENCY_ORDER: [(UrgencyLevel, f64); 5] = [
    (UrgencyLevel::Silent, 0.0),
    (UrgencyLevel::Low, 1.0),
    (UrgencyLevel::Medium, 2.0),
    (UrgencyLevel::High, 3.0),
    (UrgencyLevel::Critical, 4.0),
];

/// What `notify()` did with one notification.
#[derive(Clone, Debug, PartialEq)]
pub struct NotificationOutcome {
    /// "chat", "dashboard": empty when nothing went out now.
    pub delivered_to: Vec<String>,
    /// Why it missed some or all of its routed channels.
    pub missed: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationPayload {
    pub level: UrgencyLevel,
    pub title: JsString,
    pub message: JsString,
    pub action_hint: Option<JsString>,
    pub source_event: Option<String>,
    pub timestamp: f64,
    pub chat_id: Option<String>,
    pub channel_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationHistoryEntry {
    pub id: f64,
    pub urgency: UrgencyLevel,
    pub title: JsString,
    pub message: JsString,
    pub delivered_to: Vec<String>,
    pub created_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BufferedNotification {
    pub id: f64,
    pub chat_id: Option<String>,
    pub channel_type: Option<String>,
    pub urgency: UrgencyLevel,
    pub title: JsString,
    pub message: JsString,
    pub action_hint: Option<JsString>,
    pub source_event: Option<String>,
    pub created_at: f64,
}

str_union!(TriggerFireResult {
    Success = "success",
    Failure = "failure",
    Deduplicated = "deduplicated",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TriggerFireHistoryEntry {
    pub id: f64,
    pub trigger_name: String,
    pub result: TriggerFireResult,
    pub duration_ms: Option<f64>,
    pub task_id: Option<String>,
    pub timestamp: f64,
}
