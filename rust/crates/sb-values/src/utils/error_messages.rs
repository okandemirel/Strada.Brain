//! `utils/error-messages.ts`: internal error messages as actionable, user-friendly text.

use sb_js::json::Value;
use sb_js::{DepthGuard, JsError, JsString, template_string, trim_units};

use crate::js_regex::{js, replace, test};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    ProvidersExhausted,
    Network,
    Budget,
    RateLimit,
    Cancelled,
    Auth,
    ContextLength,
    TaskInterrupted,
    Unknown,
}

js_regex!(
    PROVIDERS_EXHAUSTED,
    r"\ball providers failed\b|\bno providers available\b",
    "i"
);
js_regex!(
    NETWORK,
    r"\bfetch failed\b|\bECONNREFUSED\b|\bENOTFOUND\b|\bnetwork ?(?:error|request failed|is unreachable|unreachable)\b",
    "i"
);
js_regex!(BUDGET, r"\bbudget (?:is )?(?:exceeded|exhausted)\b", "i");
js_regex!(RATE_LIMIT, r"\brate limit", "i");
js_regex!(CANCELLED, r"\btask cancelled\b|\baborted\b", "i");
js_regex!(
    CONTEXT_LENGTH,
    r"\bcontext length\b|\btoo many tokens\b|\bmaximum context\b",
    "i"
);
js_regex!(
    AUTH,
    r"\b(?:API error|HTTP|status(?: code)?:?) 401\b|^401\b|\bunauthorized\b|\binvalid api key\b|\bauthentication(?:_error\b| (?:failed|error|required)\b)",
    "i"
);
js_regex!(TASK_INTERRUPTED, r"\btask interrupted\b", "i");

/// Order matters when a message carries two.
fn classify(message: &[u16]) -> Category {
    use Category as C;
    [
        (C::ProvidersExhausted, &PROVIDERS_EXHAUSTED),
        (C::Network, &NETWORK),
        (C::Budget, &BUDGET),
        (C::RateLimit, &RATE_LIMIT),
        (C::Cancelled, &CANCELLED),
        (C::ContextLength, &CONTEXT_LENGTH),
        (C::Auth, &AUTH),
        (C::TaskInterrupted, &TASK_INTERRUPTED),
    ]
    .into_iter()
    .find(|(_, pattern)| test(pattern, message))
    .map_or(C::Unknown, |(category, _)| category)
}

fn interactive_message(category: Category) -> Option<&'static str> {
    use Category as C;
    match category {
        C::ProvidersExhausted => Some(
            "All AI providers are currently unavailable. Please check your API keys and provider configuration.",
        ),
        C::Network => Some(
            "Could not connect to the AI provider. Please check your network connection and whether the service is running.",
        ),
        C::Budget => Some(
            "Request budget exceeded. Please try a shorter request or wait before trying again.",
        ),
        C::RateLimit => Some("Rate limit reached. Please wait a moment before trying again."),
        C::Cancelled => Some("The request was cancelled."),
        C::Auth => Some(
            "Authentication failed with the AI provider. Please check your API key configuration.",
        ),
        C::ContextLength => Some(
            "The conversation is too long for the current model. Try starting a new conversation or use a model with a larger context window.",
        ),
        C::TaskInterrupted | C::Unknown => None,
    }
}

fn task_message(category: Category) -> Option<&'static str> {
    use Category as C;
    match category {
        C::ProvidersExhausted => Some(
            "I couldn't complete this task because no AI provider is available right now. Please check your provider configuration.",
        ),
        C::Network => Some(
            "I couldn't complete this task because the AI provider is unreachable. Please check your network connection.",
        ),
        C::Budget => Some("This task was stopped because the request budget was exceeded."),
        C::Cancelled => Some("This task was cancelled."),
        C::RateLimit | C::Auth | C::ContextLength | C::TaskInterrupted | C::Unknown => None,
    }
}

/// What was thrown: `error instanceof Error ? error.message : String(error ?? "")`.
#[derive(Clone, Copy, Debug)]
pub enum Thrown<'a> {
    /// The message of an `Error`.
    Error(&'a JsString),
    /// Anything else.
    Value(&'a Value),
}

fn message_of(error: Thrown<'_>) -> Result<JsString, JsError> {
    Ok(match error {
        Thrown::Error(message) => message.clone(),
        Thrown::Value(Value::Undefined | Value::Null) => JsString::new(),
        Thrown::Value(Value::String(text)) => text.clone(),
        Thrown::Value(other) => JsString::from(template_string(other, &mut DepthGuard::new(1000))?),
    })
}

fn around(before: &str, brief: &JsString, after: &str) -> JsString {
    let mut out = JsString::from(before);
    out.push(brief);
    out.push_str(after);
    out
}

/// `classifyErrorMessage`.
///
/// # Errors
///
/// What `String(error)` throws for a value that has no primitive form.
pub fn classify_error_message(error: Thrown<'_>) -> Result<JsString, JsError> {
    let message = message_of(error)?;
    if let Some(mapped) = interactive_message(classify(message.units())) {
        return Ok(JsString::from(mapped));
    }
    let brief = sanitize_brief(&message);
    Ok(if brief.is_empty() {
        JsString::from("An unexpected error occurred. Please try again.")
    } else {
        around("An error occurred: ", &brief, ". Please try again.")
    })
}

/// `classifyTaskErrorMessage`: for background task failures.
pub fn classify_task_error_message(error: &JsString) -> JsString {
    let category = classify(error.units());
    // Interrupted-task messages are already user-friendly (startup recovery).
    if category == Category::TaskInterrupted {
        return error.clone();
    }
    if let Some(mapped) = task_message(category) {
        return JsString::from(mapped);
    }
    let brief = sanitize_brief(error);
    if brief.is_empty() {
        JsString::from("This task failed unexpectedly. You can try submitting it again.")
    } else {
        around(
            "Task failed: ",
            &brief,
            ". You can try submitting it again.",
        )
    }
}

/// `describeToolError`: a thrown tool error, as the model should read it.
///
/// # Errors
///
/// What `String(error)` throws for a value that has no primitive form.
pub fn describe_tool_error(error: Thrown<'_>) -> Result<JsString, JsError> {
    let brief = sanitize_brief(&message_of(error)?);
    Ok(if brief.is_empty() {
        JsString::from("the tool threw without a message")
    } else {
        brief
    })
}

js_regex!(
    ABSOLUTE_PATH,
    r"(?:^|\s)(\/(?:Users|home|var|tmp|etc|opt|usr|private)[^\s:,]*)",
    "g"
);
js_regex!(
    KEY_LIKE,
    r"(?:sk-|sk-ant-|key-|token-|ghp_|gho_|xox[bpas]-|AKIA|AIza|eyJ)[a-zA-Z0-9_\-.]{6,}",
    "gi"
);
js_regex!(STACK_NOISE, r"\s+at\s+.*", "g");
js_regex!(SOURCE_REFERENCE, r"\b\w+\.(?:ts|js|mjs):\d+", "g");
js_regex!(SPACES, r"\s+", "g");

/// A brief, safe-to-display snippet of an error message.
fn sanitize_brief(raw: &JsString) -> JsString {
    let mut text = replace(&ABSOLUTE_PATH, raw.units(), " ");
    text = replace(&KEY_LIKE, &text, "[redacted]");
    text = replace(&STACK_NOISE, &text, "");
    text = replace(&SOURCE_REFERENCE, &text, "");
    text = replace(&SPACES, &text, " ");
    let mut text = trim_units(&text).to_vec();
    if text.len() > 120 {
        text.truncate(117);
        text.extend("...".encode_utf16());
    }
    js(text)
}
