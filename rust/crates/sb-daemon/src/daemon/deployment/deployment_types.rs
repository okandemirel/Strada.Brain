//! `src/daemon/deployment/deployment-types.ts`.

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};

pub use sb_contracts::config::subsystem_config_types::DeploymentConfig;
pub use sb_contracts::daemon::daemon_types::CircuitState;

/// What a deployment step throws: `error.name` and `error.message`.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct DeployError {
    pub name: String,
    pub message: String,
}

impl DeployError {
    pub fn new(message: impl Into<String>) -> Self {
        DeployError {
            name: "Error".to_owned(),
            message: message.into(),
        }
    }

    /// `String(error)`.
    pub fn to_js_string(&self) -> String {
        match (self.name.is_empty(), self.message.is_empty()) {
            (_, true) => self.name.clone(),
            (true, false) => self.message.clone(),
            (false, false) => format!("{}: {}", self.name, self.message),
        }
    }
}

impl From<sb_js::JsError> for DeployError {
    fn from(error: sb_js::JsError) -> Self {
        DeployError {
            name: format!("{:?}", error.kind),
            message: error.message,
        }
    }
}

impl From<DeployError> for AppError {
    fn from(error: DeployError) -> Self {
        AppError {
            name: error.name,
            ..AppError::new(error.message)
        }
    }
}

impl From<sb_sqlite::DbError> for DeployError {
    fn from(error: sb_sqlite::DbError) -> Self {
        DeployError {
            name: error.name().to_owned(),
            message: error.message().to_owned(),
        }
    }
}

impl From<sb_proc::host::ProcError> for DeployError {
    fn from(error: sb_proc::host::ProcError) -> Self {
        DeployError {
            name: error.name().to_owned(),
            message: error.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadinessResult {
    pub ready: bool,
    pub reason: Option<String>,
    pub test_passed: bool,
    pub git_clean: bool,
    pub branch_match: bool,
    pub timestamp: f64,
    pub cached: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployResult {
    pub success: bool,
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub stdout: JsString,
    pub stderr: JsString,
    pub duration_ms: f64,
}

/// A row of `deployment_log`. The original passes the columns through as they are stored; an
/// absent one (`?? undefined`) is [`Value::Undefined`].
#[derive(Clone, Debug, PartialEq)]
pub struct DeploymentLogEntry {
    pub id: Value,
    pub proposed_at: Value,
    pub approved_at: Value,
    pub approved_by: Value,
    pub agent_id: Value,
    pub status: Value,
    pub script_output: Value,
    pub duration: Value,
    pub error: Value,
}

impl DeploymentLogEntry {
    /// The object of the original, keys in its order.
    pub fn to_value(&self) -> Value {
        let mut object = Object::new();
        for (key, value) in [
            ("id", &self.id),
            ("proposedAt", &self.proposed_at),
            ("approvedAt", &self.approved_at),
            ("approvedBy", &self.approved_by),
            ("agentId", &self.agent_id),
            ("status", &self.status),
            ("scriptOutput", &self.script_output),
            ("duration", &self.duration),
            ("error", &self.error),
        ] {
            object.insert(key, value.clone());
        }
        Value::Object(object)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeploymentStats {
    pub total_deployments: f64,
    pub successful: f64,
    pub failed: f64,
    pub last_deployment: Option<DeploymentLogEntry>,
    pub circuit_breaker_state: CircuitState,
}
