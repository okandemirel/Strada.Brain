//! `dashboard/metrics.ts`: token usage, tool calls, session stats and recent tool errors.
//! One thread owns it; the methods take `&self` so that it can be shared.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};

use crate::host::date_now;

const MAX_RECENT_TOKENS: usize = 100;
const MAX_RECENT_ERRORS_PER_TOOL: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct TokenUsage {
    pub input_tokens: f64,
    pub output_tokens: f64,
    /// A `Date`, as epoch milliseconds.
    pub timestamp: f64,
    pub provider: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolError {
    pub message: JsString,
    pub timestamp: f64,
}

/// The array of one tool's errors. A snapshot holds the collector's own array, as the original
/// does, so a later call shows in an earlier snapshot.
pub type ToolErrors = Rc<RefCell<Vec<ToolError>>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MemoryStats {
    pub total_entries: f64,
    pub has_analysis_cache: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TotalTokens {
    pub input: f64,
    pub output: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecurityStats {
    pub secrets_sanitized: f64,
    pub tools_blocked: f64,
}

#[derive(Clone, Debug)]
pub struct DashboardSnapshot {
    pub uptime: f64,
    pub total_messages: f64,
    pub total_tokens: TotalTokens,
    pub active_sessions: f64,
    pub recent_token_usage: Vec<TokenUsage>,
    /// Tool name to count, keys in the order of `Object.keys`.
    pub tool_call_counts: Object,
    pub tool_error_counts: Object,
    /// In the order of the tools' first recorded error.
    pub recent_tool_errors: Vec<(String, ToolErrors)>,
    pub provider_name: String,
    pub memory_stats: Option<MemoryStats>,
    pub read_only_mode: bool,
    pub security_stats: Option<SecurityStats>,
}

fn record<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().collect())
}

/// `Object.fromEntries` of the tools' error lists.
fn errors_object(entries: &[(String, ToolErrors)]) -> Value {
    let mut out = Object::new();
    for (name, errors) in entries {
        let list = errors
            .borrow()
            .iter()
            .map(|e| {
                record([
                    ("message", e.message.clone().into()),
                    ("timestamp", e.timestamp.into()),
                ])
            })
            .collect::<Vec<_>>();
        out.insert(name.as_str(), Value::Array(list));
    }
    Value::Object(out)
}

impl DashboardSnapshot {
    /// The snapshot as `JSON.stringify` sees it, a date as its ISO text.
    pub fn to_value(&self) -> Value {
        let usage = self
            .recent_token_usage
            .iter()
            .map(|u| {
                let time = sb_js::date::to_iso_string(u.timestamp);
                record([
                    ("inputTokens", u.input_tokens.into()),
                    ("outputTokens", u.output_tokens.into()),
                    ("timestamp", time.map_or(Value::Null, Value::from)),
                    ("provider", u.provider.as_str().into()),
                ])
            })
            .collect::<Vec<_>>();
        record([
            ("uptime", self.uptime.into()),
            ("totalMessages", self.total_messages.into()),
            (
                "totalTokens",
                record([
                    ("input", self.total_tokens.input.into()),
                    ("output", self.total_tokens.output.into()),
                ]),
            ),
            ("activeSessions", self.active_sessions.into()),
            ("recentTokenUsage", Value::Array(usage)),
            (
                "toolCallCounts",
                Value::Object(self.tool_call_counts.clone()),
            ),
            (
                "toolErrorCounts",
                Value::Object(self.tool_error_counts.clone()),
            ),
            ("recentToolErrors", errors_object(&self.recent_tool_errors)),
            ("providerName", self.provider_name.as_str().into()),
            (
                "memoryStats",
                self.memory_stats.map_or(Value::Null, |m| {
                    record([
                        ("totalEntries", m.total_entries.into()),
                        ("hasAnalysisCache", m.has_analysis_cache.into()),
                    ])
                }),
            ),
            ("readOnlyMode", self.read_only_mode.into()),
            (
                "securityStats",
                self.security_stats.map_or(Value::Null, |s| {
                    record([
                        ("secretsSanitized", s.secrets_sanitized.into()),
                        ("toolsBlocked", s.tools_blocked.into()),
                    ])
                }),
            ),
        ])
    }
}

/// The per-call observer. An `Err` is what it threw, which the collector swallows.
pub type ToolCallObserver = Rc<dyn Fn(&str, f64, bool) -> Result<(), String>>;

pub struct MetricsCollector {
    start_time: f64,
    total_messages: Cell<f64>,
    total_input_tokens: Cell<f64>,
    total_output_tokens: Cell<f64>,
    active_sessions: Cell<f64>,
    provider_name: RefCell<String>,
    read_only_mode: Cell<bool>,
    secrets_sanitized: Cell<f64>,
    /// Redactions counted from any thread: see [`MetricsCollector::sanitized_counter`].
    sanitized_elsewhere: Arc<AtomicU64>,
    tools_blocked: Cell<f64>,
    recent_token_usage: RefCell<Vec<TokenUsage>>,
    tool_call_counts: RefCell<Vec<(String, f64)>>,
    tool_error_counts: RefCell<Vec<(String, f64)>>,
    recent_tool_errors: RefCell<Vec<(String, ToolErrors)>>,
    tool_call_observer: RefCell<Option<ToolCallObserver>>,
}

fn add(cell: &Cell<f64>, by: f64) {
    cell.set(cell.get() + by);
}

fn count(counts: &RefCell<Vec<(String, f64)>>, name: &str) {
    let mut counts = counts.borrow_mut();
    match counts.iter_mut().find(|(k, _)| k == name) {
        Some(entry) => entry.1 += 1.0,
        None => counts.push((name.to_owned(), 1.0)),
    }
}

fn counted(counts: &RefCell<Vec<(String, f64)>>) -> Object {
    counts
        .borrow()
        .iter()
        .map(|(k, v)| (k.as_str(), Value::Number(*v)))
        .collect()
}

impl Default for MetricsCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsCollector {
    pub fn new() -> Self {
        MetricsCollector {
            start_time: date_now(),
            total_messages: Cell::new(0.0),
            total_input_tokens: Cell::new(0.0),
            total_output_tokens: Cell::new(0.0),
            active_sessions: Cell::new(0.0),
            provider_name: RefCell::new("unknown".to_owned()),
            read_only_mode: Cell::new(false),
            secrets_sanitized: Cell::new(0.0),
            sanitized_elsewhere: Arc::default(),
            tools_blocked: Cell::new(0.0),
            recent_token_usage: RefCell::default(),
            tool_call_counts: RefCell::default(),
            tool_error_counts: RefCell::default(),
            recent_tool_errors: RefCell::default(),
            tool_call_observer: RefCell::default(),
        }
    }

    /// Epoch milliseconds.
    pub fn get_start_time(&self) -> f64 {
        self.start_time
    }

    pub fn record_message(&self) {
        add(&self.total_messages, 1.0);
    }

    pub fn record_token_usage(&self, input: f64, output: f64, provider: impl Into<String>) {
        let provider = provider.into();
        add(&self.total_input_tokens, input);
        add(&self.total_output_tokens, output);
        self.provider_name.borrow_mut().clone_from(&provider);
        let mut recent = self.recent_token_usage.borrow_mut();
        recent.push(TokenUsage {
            input_tokens: input,
            output_tokens: output,
            timestamp: date_now(),
            provider,
        });
        // Keep only recent entries.
        if recent.len() > MAX_RECENT_TOKENS {
            let excess = recent.len() - MAX_RECENT_TOKENS;
            recent.drain(..excess);
        }
    }

    /// Registers the per-call observer, replacing any previous one.
    pub fn set_tool_call_observer(&self, observer: Option<ToolCallObserver>) {
        *self.tool_call_observer.borrow_mut() = observer;
    }

    /// Fails only as the redaction of the error message fails, after the counts.
    pub fn record_tool_call(
        &self,
        name: &str,
        duration_ms: f64,
        success: bool,
        error_message: Option<&JsString>,
    ) -> Result<(), JsError> {
        // Not borrowed during the call: the observer may call back.
        let observer = self.tool_call_observer.borrow().clone();
        if let Some(observer) = observer {
            // Observer failures must never break the caller's tool execution.
            let _ = observer(name, duration_ms, success);
        }
        count(&self.tool_call_counts, name);
        if success {
            return Ok(());
        }
        count(&self.tool_error_counts, name);
        let Some(message) = error_message.filter(|m| !m.is_empty()) else {
            return Ok(());
        };
        let found = self
            .recent_tool_errors
            .borrow()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| Rc::clone(v));
        // Redacted on the way in: the message is a failed tool's raw output, and the snapshot
        // hands it to the metrics endpoint.
        let message = sb_log::sanitize_secrets_quiet(message.clone())?;
        let is_new = found.is_none();
        let errors = found.unwrap_or_default();
        {
            let mut list = errors.borrow_mut();
            list.push(ToolError {
                message,
                timestamp: date_now(),
            });
            if list.len() > MAX_RECENT_ERRORS_PER_TOOL {
                list.remove(0);
            }
        }
        if is_new {
            self.recent_tool_errors
                .borrow_mut()
                .push((name.to_owned(), errors));
        }
        Ok(())
    }

    /// Recent error messages grouped by tool name: copies.
    pub fn get_recent_tool_errors(&self) -> Vec<(String, ToolErrors)> {
        self.recent_tool_errors
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), Rc::new(RefCell::new(v.borrow().clone()))))
            .collect()
    }

    pub fn set_active_sessions(&self, count: f64) {
        self.active_sessions.set(count);
    }

    pub fn get_active_sessions(&self) -> f64 {
        self.active_sessions.get()
    }

    pub fn set_read_only_mode(&self, enabled: bool) {
        self.read_only_mode.set(enabled);
    }

    /// `count` defaults to 1.
    pub fn record_secret_sanitized(&self, count: Option<f64>) {
        add(&self.secrets_sanitized, count.unwrap_or(1.0));
    }

    /// The count of `recordSecretSanitized` for a redaction on a thread that does not hold this
    /// collector: what is added here is in [`MetricsCollector::get_snapshot`].
    pub fn sanitized_counter(&self) -> Arc<AtomicU64> {
        self.sanitized_elsewhere.clone()
    }

    pub fn record_tool_blocked(&self) {
        add(&self.tools_blocked, 1.0);
    }

    pub fn get_snapshot(&self, memory_stats: Option<MemoryStats>) -> DashboardSnapshot {
        DashboardSnapshot {
            uptime: date_now() - self.start_time,
            total_messages: self.total_messages.get(),
            total_tokens: TotalTokens {
                input: self.total_input_tokens.get(),
                output: self.total_output_tokens.get(),
            },
            active_sessions: self.active_sessions.get(),
            recent_token_usage: self.recent_token_usage.borrow().clone(),
            tool_call_counts: counted(&self.tool_call_counts),
            tool_error_counts: counted(&self.tool_error_counts),
            recent_tool_errors: self.recent_tool_errors.borrow().clone(),
            provider_name: self.provider_name.borrow().clone(),
            memory_stats,
            read_only_mode: self.read_only_mode.get(),
            security_stats: Some(SecurityStats {
                secrets_sanitized: self.secrets_sanitized.get()
                    + self.sanitized_elsewhere.load(Ordering::Relaxed) as f64,
                tools_blocked: self.tools_blocked.get(),
            }),
        }
    }
}
