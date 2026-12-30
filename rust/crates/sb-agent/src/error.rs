//! What the shell throws. The text is the original's.

use sb_contracts::AppError;
use sb_js::JsError;
use sb_log::logger::NotInitialized;
use sb_session::SessionError;

#[derive(Debug, Clone, thiserror::Error)]
pub enum AgentError {
    /// What a collaborator threw.
    #[error(transparent)]
    App(#[from] AppError),
    /// A `TypeError` or `RangeError` of the engine.
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    #[error(transparent)]
    Session(#[from] SessionError),
    /// `getLogger()` before there is a logger.
    #[error("Logger not initialized. Call createLogger() first.")]
    NoLogger,
    /// An error of a class of its own: its `name` and `message`.
    #[error("{message}")]
    Named { name: String, message: String },
}

impl From<NotInitialized> for AgentError {
    fn from(_: NotInitialized) -> Self {
        AgentError::NoLogger
    }
}

impl AgentError {
    /// `new Error(message)`.
    pub fn other(message: impl Into<String>) -> Self {
        AgentError::Named {
            name: "Error".to_owned(),
            message: message.into(),
        }
    }

    /// `error.name`.
    pub fn name(&self) -> String {
        match self {
            AgentError::App(e) => e.name.clone(),
            AgentError::Js(e) => kind_name(e.kind).to_owned(),
            AgentError::Session(SessionError::Collaborator(e)) => e.name.clone(),
            AgentError::Session(SessionError::Js(e)) => kind_name(e.kind).to_owned(),
            AgentError::Session(_) | AgentError::NoLogger => "Error".to_owned(),
            AgentError::Named { name, .. } => name.clone(),
        }
    }

    /// `error.message`.
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// `String(error)`.
    pub fn to_js_string(&self) -> String {
        let (name, message) = (self.name(), self.message());
        match (name.is_empty(), message.is_empty()) {
            (true, _) => message,
            (false, true) => name,
            (false, false) => format!("{name}: {message}"),
        }
    }

    /// The `AppError` a lower crate takes for it.
    pub fn into_app_error(self) -> AppError {
        match self {
            AgentError::App(e) | AgentError::Session(SessionError::Collaborator(e)) => e,
            other => AppError {
                name: other.name(),
                ..AppError::new(other.message())
            },
        }
    }
}

impl From<sb_prompt::PromptError> for AgentError {
    fn from(error: sb_prompt::PromptError) -> Self {
        match error {
            sb_prompt::PromptError::Js(e) => AgentError::Js(e),
            sb_prompt::PromptError::Thrown(message) => AgentError::other(message),
            error @ sb_prompt::PromptError::InvalidTime => AgentError::Named {
                name: "RangeError".to_owned(),
                message: error.to_string(),
            },
        }
    }
}

fn kind_name(kind: sb_js::ErrorKind) -> &'static str {
    match kind {
        sb_js::ErrorKind::SyntaxError => "SyntaxError",
        sb_js::ErrorKind::TypeError => "TypeError",
        sb_js::ErrorKind::RangeError => "RangeError",
    }
}

impl From<sb_turn::agents::orchestrator_intervention_pipeline::InterventionError> for AgentError {
    fn from(error: sb_turn::agents::orchestrator_intervention_pipeline::InterventionError) -> Self {
        use sb_turn::agents::orchestrator_intervention_pipeline::InterventionError;
        match error {
            InterventionError::App(e) => AgentError::App(e),
            InterventionError::Js(e) => AgentError::Js(e),
            other => AgentError::other(other.to_string()),
        }
    }
}
