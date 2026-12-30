//! The circuit breaker of a tool that keeps failing.

use hashlink::LinkedHashMap;
use sb_js::JsString;
use sb_rt::date_now;

use super::Orchestrator;

/// How long a tripped breaker refuses before admitting one probe call.
pub const TOOL_BREAKER_COOLDOWN_MS: f64 = 60_000.0;
pub const MAX_CONSECUTIVE_TOOL_ERRORS: f64 = 3.0;
/// How many failures on different targets before a tool is presumed broken.
pub const MAX_DISTINCT_TOOL_ERRORS: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeLabel {
    Run,
    Conversation,
}

impl ScopeLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Conversation => "conversation",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Errors {
    count: f64,
    tripped_at_ms: Option<f64>,
}

/// Per scope, per tool and per tool and target.
pub(crate) type Breakers = LinkedHashMap<String, LinkedHashMap<JsString, Errors>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measured {
    SameTarget,
    AcrossTargets,
}

impl Measured {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SameTarget => "same target",
            Self::AcrossTargets => "across targets",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreakerVerdict {
    pub count: f64,
    pub measured: Measured,
    pub retry_after_ms: f64,
}

/// `` `${toolName}\u0000${target ?? ""}` ``.
fn repeat_key(tool_name: &str, target: Option<&JsString>) -> JsString {
    let mut key = JsString::from(tool_name);
    key.push_str("\u{0}");
    if let Some(target) = target {
        key.push(target);
    }
    key
}

impl Orchestrator {
    /// The breaker's scope. See `run_scope`.
    pub fn tool_breaker_scope(&self, chat_id: &str) -> (String, super::ScopeLabel) {
        self.run_scope(chat_id)
    }

    /// Updates the consecutive error counters of a tool in a scope. A success resets them.
    pub fn track_tool_error(
        &self,
        scope: &str,
        tool_name: &str,
        is_error: bool,
        target: Option<&JsString>,
    ) {
        let repeat = repeat_key(tool_name, target);
        let tool = JsString::from(tool_name);
        let mut breakers = self.tool_consecutive_errors.borrow_mut();
        if is_error {
            if !breakers.contains_key(scope) {
                breakers.insert(scope.to_owned(), LinkedHashMap::new());
            }
            let Some(errors) = breakers.get_mut(scope) else {
                return;
            };
            for key in [tool, repeat] {
                let previous = errors.get(&key).copied();
                errors.replace(
                    key,
                    Errors {
                        count: previous.map_or(0.0, |p| p.count) + 1.0,
                        tripped_at_ms: previous.and_then(|p| p.tripped_at_ms),
                    },
                );
            }
        } else if let Some(errors) = breakers.get_mut(scope) {
            // A success clears both: the tool works, and it works on this target.
            errors.remove(&tool);
            errors.remove(&repeat);
            if errors.is_empty() {
                breakers.remove(scope);
            }
        }
    }

    /// Is this call worth refusing? The same call repeated is a loop and stops early; a tool
    /// failing on target after target is only presumed broken after many.
    pub fn tool_is_circuit_broken(
        &self,
        scope: &str,
        tool_name: &str,
        target: Option<&JsString>,
        now_ms: Option<f64>,
    ) -> Option<BreakerVerdict> {
        let now_ms = now_ms.unwrap_or_else(date_now);
        let mut breakers = self.tool_consecutive_errors.borrow_mut();
        let errors = breakers.get_mut(scope)?;
        // After the cooldown one probe is admitted, by decaying the count to just under the
        // threshold.
        let mut check = |key: JsString, threshold: f64, measured: Measured| {
            let entry = errors.get_mut(&key)?;
            if entry.count < threshold {
                return None;
            }
            let count = entry.count;
            let Some(tripped_at) = entry.tripped_at_ms else {
                entry.tripped_at_ms = Some(now_ms);
                return Some(BreakerVerdict {
                    count,
                    measured,
                    retry_after_ms: TOOL_BREAKER_COOLDOWN_MS,
                });
            };
            let elapsed = now_ms - tripped_at;
            if elapsed < TOOL_BREAKER_COOLDOWN_MS {
                return Some(BreakerVerdict {
                    count,
                    measured,
                    retry_after_ms: TOOL_BREAKER_COOLDOWN_MS - elapsed,
                });
            }
            *entry = Errors {
                count: threshold - 1.0,
                tripped_at_ms: None,
            };
            None
        };
        check(
            repeat_key(tool_name, target),
            MAX_CONSECUTIVE_TOOL_ERRORS,
            Measured::SameTarget,
        )
        .or_else(|| {
            check(
                JsString::from(tool_name),
                MAX_DISTINCT_TOOL_ERRORS,
                Measured::AcrossTargets,
            )
        })
    }
}
