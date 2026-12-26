//! `SlackConfig` and the HTTP receiver's port.

use sb_js::JsString;
use sb_js::json::{Value, stringify};

/// `SlackConfig`.
#[derive(Clone, Debug, Default)]
pub struct SlackConfig {
    pub bot_token: String,
    pub signing_secret: String,
    pub app_token: Option<String>,
    pub socket_mode: Option<bool>,
    /// The HTTP receiver's port; 3000 when unset.
    pub port: Option<f64>,
    /// The address the HTTP receiver binds; loopback unless `BIND_HOST` says otherwise.
    pub host: Option<String>,
    pub allowed_workspaces: Option<Vec<String>>,
    pub allowed_user_ids: Option<Vec<String>>,
}

/// The HTTP receiver's port when `SLACK_HTTP_PORT` is unset: Bolt's own default.
pub const DEFAULT_SLACK_HTTP_PORT: f64 = 3000.0;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("Invalid SLACK_HTTP_PORT {shown}: expected a port number 1-65535")]
pub struct SlackPortError {
    pub shown: String,
}

/// `resolveSlackHttpPort`: `SLACK_HTTP_PORT` (`raw`), else 3000; an invalid value throws.
pub fn resolve_slack_http_port(raw: Option<&str>) -> Result<f64, SlackPortError> {
    let Some(raw) = raw.filter(|r| !sb_js::trim(r).is_empty()) else {
        return Ok(DEFAULT_SLACK_HTTP_PORT);
    };
    let parsed = sb_js::number::to_number(sb_js::trim(raw));
    if parsed.fract() == 0.0 && (1.0..=65535.0).contains(&parsed) {
        return Ok(parsed);
    }
    Err(SlackPortError {
        shown: stringify(&Value::from(JsString::from(raw))).unwrap_or_default(),
    })
}
