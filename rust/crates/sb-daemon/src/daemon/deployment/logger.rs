//! The logger the deployment classes are given (`params.logger` of the deployment stage).

use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Logger, Meta};

pub trait DeployLogger {
    fn debug(&self, message: &str, meta: Option<Meta>);
    fn info(&self, message: &str, meta: Option<Meta>);
    fn warn(&self, message: &str, meta: Option<Meta>);
    fn error(&self, message: &str, meta: Option<Meta>);
    /// `warn` with a message that may hold half of a surrogate pair.
    fn warn_units(&self, message: JsString);
}

impl DeployLogger for Logger {
    fn debug(&self, message: &str, meta: Option<Meta>) {
        let _ = Logger::debug(self, message, meta);
    }
    fn info(&self, message: &str, meta: Option<Meta>) {
        let _ = Logger::info(self, message, meta);
    }
    fn warn(&self, message: &str, meta: Option<Meta>) {
        let _ = Logger::warn(self, message, meta);
    }
    fn error(&self, message: &str, meta: Option<Meta>) {
        let _ = Logger::error(self, message, meta);
    }
    fn warn_units(&self, message: JsString) {
        let _ = Logger::warn(self, message, None);
    }
}

pub(crate) fn meta<const N: usize>(entries: [(&str, Value); N]) -> Option<Meta> {
    let mut meta = Meta::new();
    for (key, value) in entries {
        meta.insert(key, value);
    }
    Some(meta)
}
