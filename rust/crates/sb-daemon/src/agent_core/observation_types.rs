//! `agent-core/observation-types.ts`.

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Object;
use sb_rt::date_now;

use crate::daemon::security::approval_queue::random_uuid;

/// Sources that can produce observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationSource {
    FileWatch,
    Git,
    Test,
    Build,
    User,
    Trigger,
    Schedule,
    TaskOutcome,
}

impl ObservationSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FileWatch => "file-watch",
            Self::Git => "git",
            Self::Test => "test",
            Self::Build => "build",
            Self::User => "user",
            Self::Trigger => "trigger",
            Self::Schedule => "schedule",
            Self::TaskOutcome => "task-outcome",
        }
    }
}

/// A single observation from the environment.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentObservation {
    pub id: String,
    pub source: ObservationSource,
    /// 0-100, base priority from the source.
    pub priority: f64,
    pub summary: JsString,
    pub context: Object,
    pub timestamp: f64,
    /// Whether the agent can do something about this.
    pub actionable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ObservationOptions {
    pub priority: Option<f64>,
    pub context: Option<Object>,
    pub actionable: Option<bool>,
}

/// `createObservation`.
pub fn create_observation(
    source: ObservationSource,
    summary: impl Into<JsString>,
    opts: ObservationOptions,
) -> AgentObservation {
    AgentObservation {
        id: random_uuid(),
        source,
        priority: opts.priority.unwrap_or(50.0),
        summary: summary.into(),
        context: opts.context.unwrap_or_default(),
        timestamp: date_now(),
        actionable: opts.actionable.unwrap_or(true),
    }
}

/// What all observers implement.
pub trait Observer {
    fn name(&self) -> &str;
    /// Pending observations, without blocking. An `Err` is what the observer threw.
    fn collect(&self) -> Result<Vec<AgentObservation>, AppError>;
    /// `start?()`.
    fn start(&self) {}
    /// `stop?()`.
    fn stop(&self) {}
    /// `recordActivity?()`: a message reached the daemon.
    fn record_activity(&self) {}
}
