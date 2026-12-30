//! The logger the deployment classes are given (`params.logger` of the deployment stage).

use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Logger, Meta};

use super::deployment_types::DeployError;

/// What a call of the logger throws into its caller.
pub type Logged = Result<(), DeployError>;

pub trait DeployLogger {
    fn debug(&self, message: &str, meta: Option<Meta>) -> Logged;
    fn info(&self, message: &str, meta: Option<Meta>) -> Logged;
    fn warn(&self, message: &str, meta: Option<Meta>) -> Logged;
    fn error(&self, message: &str, meta: Option<Meta>) -> Logged;
    /// `warn` with a message that may hold half of a surrogate pair.
    fn warn_units(&self, message: JsString) -> Logged;
}

impl DeployLogger for Logger {
    fn debug(&self, message: &str, meta: Option<Meta>) -> Logged {
        Ok(Logger::debug(self, message, meta)?)
    }
    fn info(&self, message: &str, meta: Option<Meta>) -> Logged {
        Ok(Logger::info(self, message, meta)?)
    }
    fn warn(&self, message: &str, meta: Option<Meta>) -> Logged {
        Ok(Logger::warn(self, message, meta)?)
    }
    fn error(&self, message: &str, meta: Option<Meta>) -> Logged {
        Ok(Logger::error(self, message, meta)?)
    }
    fn warn_units(&self, message: JsString) -> Logged {
        Ok(Logger::warn(self, message, None)?)
    }
}

pub(crate) fn meta<const N: usize>(entries: [(&str, Value); N]) -> Option<Meta> {
    let mut meta = Meta::new();
    for (key, value) in entries {
        meta.insert(key, value);
    }
    Some(meta)
}
