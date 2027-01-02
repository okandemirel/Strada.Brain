//! `daemon/triggers/webhook-trigger.ts`: the buffer of POSTed events, the endpoint's rate
//! limit and its two ways of authentication.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_contracts::daemon::daemon_types::{ITrigger, TriggerMetadata, TriggerState, TriggerType};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_js::number::parse_int;
use sb_js::{DepthGuard, JsString, template_units};
use sb_rt::date_now;

#[derive(Clone, Debug, PartialEq)]
pub struct WebhookEvent {
    /// Whatever the request held; turned into text when it is described.
    pub action: Value,
    pub source: Option<JsString>,
    pub context: Option<Value>,
    pub timestamp: f64,
}

/// Events held between fires; more are dropped.
const MAX_PENDING: usize = 1_000;

pub struct WebhookTrigger {
    metadata: RefCell<TriggerMetadata>,
    pending_events: RefCell<Vec<WebhookEvent>>,
    default_action: JsString,
}

impl WebhookTrigger {
    pub fn new(name: &str, default_action: &JsString, cooldown_seconds: Option<f64>) -> Self {
        WebhookTrigger {
            metadata: RefCell::new(TriggerMetadata {
                name: name.to_owned(),
                description: default_action.clone(),
                r#type: TriggerType::Webhook,
                cooldown_seconds,
            }),
            pending_events: RefCell::default(),
            default_action: default_action.clone(),
        }
    }

    pub fn push_event(&self, action: Value, source: Option<JsString>, context: Option<Value>) {
        let mut pending = self.pending_events.borrow_mut();
        if pending.len() >= MAX_PENDING {
            return;
        }
        pending.push(WebhookEvent {
            action,
            source,
            context,
            timestamp: date_now(),
        });
    }

    /// `None` with nothing pending; an error where `${action}` throws.
    fn summary(&self) -> Option<Result<JsString, AppError>> {
        let pending = self.pending_events.borrow();
        let first = pending.first()?;
        let action = match template_units(&first.action, &mut DepthGuard::new(4400)) {
            Ok(action) => action,
            Err(error) => {
                return Some(Err(AppError {
                    name: format!("{:?}", error.kind),
                    ..AppError::new(error.message)
                }));
            }
        };
        let mut out = JsString::from("Webhook received: ");
        out.push(&action);
        if let Some(source) = first.source.as_ref().filter(|s| !s.is_empty()) {
            out.push_str(" from ");
            out.push(source);
        }
        out.push_str(&format!(". {} event(s). Action: ", pending.len()));
        out.push(&self.default_action);
        Some(Ok(out))
    }
}

impl ITrigger for WebhookTrigger {
    fn metadata(&self) -> TriggerMetadata {
        self.metadata.borrow().clone()
    }

    fn should_fire(&self, _now: f64) -> Result<bool, AppError> {
        Ok(!self.pending_events.borrow().is_empty())
    }

    fn on_fired(&self, _now: f64) -> Result<(), AppError> {
        if let Some(summary) = self.summary() {
            self.metadata.borrow_mut().description = summary?;
            self.pending_events.borrow_mut().clear();
        }
        Ok(())
    }

    fn preview_fire_description(&self, _now: f64) -> Option<Result<JsString, AppError>> {
        Some(
            self.summary()
                .unwrap_or_else(|| Ok(self.metadata.borrow().description.clone())),
        )
    }

    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }

    fn get_state(&self) -> TriggerState {
        TriggerState::Active
    }

    fn dispose(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        self.pending_events.borrow_mut().clear();
        Some(Box::pin(std::future::ready(Ok(()))))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateLimit {
    pub max_requests: f64,
    pub window_ms: f64,
}

/// `10/min`, `100/hour`, `5/sec`; anything else is 10 a minute.
pub fn parse_rate_limit(rate: &str) -> RateLimit {
    let parsed = rate.split_once('/').and_then(|(count, unit)| {
        let window_ms = match unit {
            "min" => 60_000.0,
            "hour" => 3_600_000.0,
            "sec" => 1_000.0,
            _ => return None,
        };
        let digits = !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| RateLimit {
            max_requests: parse_int(count, 10),
            window_ms,
        })
    });
    parsed.unwrap_or(RateLimit {
        max_requests: 10.0,
        window_ms: 60_000.0,
    })
}

/// A sliding window for each source.
pub struct WebhookRateLimiter {
    max_requests: f64,
    window_ms: f64,
    windows: RefCell<HashMap<String, Vec<f64>>>,
}

impl WebhookRateLimiter {
    pub fn new(max_requests: f64, window_ms: f64) -> Self {
        WebhookRateLimiter {
            max_requests,
            window_ms,
            windows: RefCell::default(),
        }
    }

    /// Whether a request of `source` may pass now; one that may is counted. The original's
    /// source is `"global"` when none is named.
    pub fn is_allowed(&self, now: f64, source: &str) -> bool {
        let mut windows = self.windows.borrow_mut();
        let timestamps = windows.entry(source.to_owned()).or_default();
        let head = timestamps
            .iter()
            .take_while(|at| **at <= now - self.window_ms)
            .count();
        timestamps.drain(..head);
        if timestamps.len() as f64 >= self.max_requests {
            return false;
        }
        timestamps.push(now);
        true
    }

    /// Drops the windows nothing is left in.
    pub fn cleanup(&self, now: f64) {
        self.windows.borrow_mut().retain(|_, timestamps| {
            let stale = timestamps
                .last()
                .is_none_or(|at| *at <= now - self.window_ms);
            !stale
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WebhookAuth {
    pub valid: bool,
    pub status: Option<u16>,
    pub message: Option<&'static str>,
}

fn refused(status: u16, message: &'static str) -> WebhookAuth {
    WebhookAuth {
        valid: false,
        status: Some(status),
        message: Some(message),
    }
}

/// `x-webhook-secret` against the secret, else `authorization` against the dashboard token.
/// With neither configured everything is refused.
pub fn validate_webhook_auth(
    secret_header: Option<&str>,
    authorization_header: Option<&str>,
    webhook_secret: Option<&str>,
    dashboard_token: Option<&str>,
) -> WebhookAuth {
    let there = |text: Option<&str>| text.filter(|t| !t.is_empty()).map(str::to_owned);
    let secret_header = there(secret_header);
    let authorization = there(authorization_header);
    let secret = there(webhook_secret);
    let token = there(dashboard_token);
    let accepted = WebhookAuth {
        valid: true,
        status: None,
        message: None,
    };

    if let (Some(expected), Some(given)) = (&secret, &secret_header) {
        return if timing_safe_compare(given, expected) {
            accepted
        } else {
            refused(401, "Invalid webhook secret")
        };
    }
    if let (Some(expected), Some(given)) = (&token, &authorization) {
        let given = given.strip_prefix("Bearer ").unwrap_or(given);
        return if timing_safe_compare(given, expected) {
            accepted
        } else {
            refused(401, "Invalid authorization token")
        };
    }
    if secret.is_none() && token.is_none() {
        return refused(403, "Webhook authentication not configured");
    }
    refused(401, "Authentication required")
}

/// Compares in a time that does not depend on where the texts differ.
fn timing_safe_compare(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let length = a.len().max(b.len()).max(1);
    let differs = (0..length).fold(0_u8, |differs, i| {
        differs | (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0))
    });
    std::hint::black_box(differs) == 0 && a.len() == b.len() && !a.is_empty()
}
