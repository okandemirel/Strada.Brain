//! `agent-core/control/capability-guard.ts`: a tool call under capability guarding. A capability
//! that is down is revived once, with a heartbeat on both sides.

use sb_contracts::AppError;
use sb_js::{JsString, to_lower_case};
use sb_rt::{CancelReason, Task, start};

use super::capability_registry::{BlockedCapabilityResult, CapabilityRegistry, build_blocked};

/// A health-probed substrate behind a capability.
pub trait CapabilityAdapter {
    fn capability_id(&self) -> &str;
    /// Tries to bring the capability back; `true` if it answered. The call is the promise's
    /// start.
    fn revive(&self) -> Task<Result<bool, AppError>>;
}

/// What a tool call threw, as the guard reads it.
pub trait ToolThrown {
    /// `${error.name}: ${error.message}` of an `Error`, else `String(error)`.
    fn error_text(&self) -> JsString;
}

impl ToolThrown for AppError {
    fn error_text(&self) -> JsString {
        format!("{}: {}", self.name, self.message).into()
    }
}

/// A thrown string.
impl ToolThrown for JsString {
    fn error_text(&self) -> JsString {
        self.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolErrorClass {
    CapabilityFailure,
    ToolLogic,
}

impl ToolErrorClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CapabilityFailure => "capability-failure",
            Self::ToolLogic => "tool-logic",
        }
    }
}

const TRANSPORT_SIGNATURES: [&str; 11] = [
    "econnrefused",
    "econnreset",
    "etimedout",
    "enotfound",
    "ehostunreach",
    "epipe",
    "socket hang up",
    "network error",
    "fetch failed",
    "connection closed",
    "connection refused",
];

/// Whether a thrown error cools the substrate. A typed cancel reason decides alone: only the
/// wall-clock and inactivity kinds do. Without one, the text does.
pub fn classify_tool_error(
    error: &(impl ToolThrown + ?Sized),
    cancel_reason: Option<&CancelReason>,
) -> ToolErrorClass {
    let failure = match cancel_reason {
        Some(reason) => matches!(
            reason,
            CancelReason::ProviderStall { .. } | CancelReason::HardTimeout { .. }
        ),
        None => {
            let text = to_lower_case(&error.error_text().to_string_lossy());
            TRANSPORT_SIGNATURES.iter().any(|sig| text.contains(sig))
        }
    };
    if failure {
        ToolErrorClass::CapabilityFailure
    } else {
        ToolErrorClass::ToolLogic
    }
}

pub struct GuardExecuteParams<'a, T, E> {
    pub registry: &'a CapabilityRegistry,
    pub capability_id: &'a str,
    /// Revives a `down` capability, once. `None` means blocked.
    pub adapter: Option<&'a dyn CapabilityAdapter>,
    /// Called around `revive`, so that a hung reconnect is not a silent window.
    pub emit_heartbeat: Option<&'a dyn Fn()>,
    /// The tool call.
    pub run: Box<dyn FnOnce() -> Task<Result<T, E>> + 'a>,
    /// The reason on the call scope's token, read only when the call throws.
    pub cancel_reason: Option<&'a dyn Fn() -> Option<CancelReason>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GuardExecuteResult<T> {
    Ok(T),
    Blocked(BlockedCapabilityResult),
}

/// Runs a tool call, attempting a `down` capability only after one revive. A thrown
/// capability failure cools the substrate and is `Blocked` once that takes it down; every other
/// error is given back as it was thrown.
pub async fn guard_execute<T, E>(
    params: GuardExecuteParams<'_, T, E>,
) -> Result<GuardExecuteResult<T>, E>
where
    T: Clone + 'static,
    E: ToolThrown + Clone + 'static,
{
    let GuardExecuteParams {
        registry,
        capability_id,
        adapter,
        emit_heartbeat,
        run,
        cancel_reason,
    } = params;
    let beat = || {
        if let Some(emit) = emit_heartbeat {
            emit();
        }
    };

    if !registry.can_attempt(capability_id) {
        beat();
        let revived = match adapter {
            Some(adapter) => {
                // `revive().catch(() => false)` is a promise of its own.
                let revive = adapter.revive();
                start(async move { revive.await.unwrap_or(false) }).await
            }
            None => false,
        };
        beat();
        if revived {
            // It answered: degraded, until a real call heals it.
            registry.record_probe_success(capability_id);
        } else {
            return Ok(GuardExecuteResult::Blocked(build_blocked(
                capability_id,
                format!("{capability_id} is unavailable and could not be revived"),
                None,
            )));
        }
    }

    match run().await {
        Ok(value) => {
            registry.record_real_success(capability_id);
            Ok(GuardExecuteResult::Ok(value))
        }
        Err(error) => {
            let text = error.error_text();
            let reason = cancel_reason.and_then(|read| read());
            if classify_tool_error(&error, reason.as_ref()) == ToolErrorClass::CapabilityFailure {
                registry.record_failure(capability_id, &text);
                if !registry.can_attempt(capability_id) {
                    let mut why = JsString::from(format!("{capability_id} failed: "));
                    why.push(&text.slice(0, Some(120)));
                    return Ok(GuardExecuteResult::Blocked(build_blocked(
                        capability_id,
                        why,
                        None,
                    )));
                }
            }
            Err(error)
        }
    }
}
