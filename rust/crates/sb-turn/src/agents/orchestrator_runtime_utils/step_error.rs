//! The category of a failed step, from its summary text.

use sb_contracts::agents::orchestrator_runtime_utils::StepErrorCategory;
use sb_js::{JsError, JsString};
use sb_values::agents::orchestrator_runtime_utils::test_failure_re;

use crate::re::fixed;

fixed!(
    TIMEOUT_RE,
    r"\btimed?\s*out\b|\bTimeout\b|\bDeadlineExceeded\b|stalled after \d+ms|operation was aborted",
    "i"
);
fixed!(
    NETWORK_RE,
    r"\bECONNREFUSED\b|\bECONNRESET\b|\bENOTFOUND\b|\bfetch failed\b|\bDNS\b|\bsocket hang up\b",
    "i"
);
fixed!(
    TOOL_UNAVAIL_RE,
    r"\bunavailable\b|bridge.*(?:disconnect|unavailable)|Tool execution failed",
    "i"
);
fixed!(
    BUILD_FAILURE,
    r"\b(?:build|compile|typecheck|lint)\b.*\b(?:fail|error)\w*\b|\b(?:fail|error)\w*\b.*\b(?:build|compile|typecheck|lint)\b|\bCS\d{4}\b|\bMSB\d{4}\b",
    "i"
);
fixed!(
    VALIDATION_RE,
    r"\bvalidation\b|\bschema\b.*\berror\b|\bInvalid argument\b",
    "i"
);
// A rejected plan blocks the agent: it must revise before writing anything.
fixed!(
    PLAN_REJECTED_RE,
    r"\bplan rejected\b|\bplan approval is still required\b",
    "i"
);
fixed!(
    AUTH_RE,
    r"\b401\b|\b403\b|\bunauthorized\b|\bforbidden\b",
    "i"
);
// Failures caused by external abort signals.
fixed!(ABORT_CAUSED_FAILURE, r"\bAborted\b|Task cancelled", "i");

/// Tool unavailability or generic execution failures: the agent cannot fix them.
pub(crate) fn non_blocking_tool_failure() -> sb_js::jsre::RegExp {
    static NON_BLOCKING: std::sync::LazyLock<sb_js::jsre::RegExp> =
        std::sync::LazyLock::new(|| {
            let sources = [&*TIMEOUT_RE, &*NETWORK_RE, &*TOOL_UNAVAIL_RE]
                .map(|re| String::from_utf16_lossy(&re.source()));
            let mut all = sources.to_vec();
            all.push(r"\bInvalid argument\b".to_owned());
            all.push(r"\bstatus[:\s]+52[24]\b".to_owned());
            all.push(r"\bHTTP\s+52[24]\b".to_owned());
            crate::re::compile(&all.join("|"), "i")
        });
    NON_BLOCKING.clone()
}

pub(crate) fn abort_caused_failure(units: &[u16]) -> Result<bool, JsError> {
    ABORT_CAUSED_FAILURE.clone().try_test(units)
}

/// `BUILD_FAILURE_RE.test(text)`.
pub fn build_failure(text: &JsString) -> Result<bool, JsError> {
    BUILD_FAILURE.clone().try_test(text.units())
}

/// Used to populate `StepResult.errorCategory` at creation time.
pub fn classify_step_error_category(summary: &JsString) -> Result<StepErrorCategory, JsError> {
    use StepErrorCategory as C;
    if summary.is_empty() {
        return Ok(C::Unknown);
    }
    let units = summary.units();
    let is = |re: &sb_js::jsre::RegExp| re.clone().try_test(units);
    // Timeout before abort: "operation was aborted" from stall timeouts is a timeout.
    Ok(if is(&TIMEOUT_RE)? {
        C::ProviderTimeout
    } else if abort_caused_failure(units)? {
        C::Abort
    } else if is(&NETWORK_RE)? {
        C::Network
    } else if is(&TOOL_UNAVAIL_RE)? {
        C::ToolUnavailable
    } else if is(&BUILD_FAILURE)? {
        C::BuildFailure
    } else if test_failure_re().test_js(summary)? {
        C::TestFailure
    } else if is(&VALIDATION_RE)? {
        C::Validation
    } else if is(&AUTH_RE)? {
        C::Auth
    } else if is(&PLAN_REJECTED_RE)? {
        C::PlanRejected
    } else {
        C::Unknown
    })
}
