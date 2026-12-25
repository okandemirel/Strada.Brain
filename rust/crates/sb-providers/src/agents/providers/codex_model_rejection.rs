//! `agents/providers/codex-model-rejection.ts`: the one contract for "the configured model is
//! not Codex-supported". The fallback chain matches on the literal phrase built here.

use sb_js::JsError;
use sb_js::number::number_to_string;

use crate::re::{fixed, test};

/// The Codex-supported model the guidance names.
pub const RECOMMENDED_CODEX_MODEL: &str = "gpt-5.4";

fn rejection_tail() -> String {
    format!(
        "Set the OpenAI model to a Codex-supported one (such as {RECOMMENDED_CODEX_MODEL}) or switch OpenAI to API-key mode."
    )
}

/// The guidance for a rejected model: the HTTP status inline (health probe), or the backend's
/// detail appended (live path).
pub fn codex_model_rejection_message(
    model: &str,
    status: Option<f64>,
    backend_detail: Option<&str>,
) -> String {
    let status = status.map_or_else(String::new, |status| {
        format!(" (HTTP {})", number_to_string(status))
    });
    let detail = backend_detail
        .filter(|detail| !detail.is_empty())
        .map_or_else(String::new, |detail| format!(" {detail}"));
    let tail = rejection_tail();
    format!(
        "The configured model \"{model}\" is not accepted by the ChatGPT/Codex subscription endpoint{status}.{detail} {tail}"
    )
}

/// The preflight summary, with no model in hand.
pub fn codex_subscription_probe_failure_message() -> String {
    format!(
        "OpenAI ChatGPT/Codex subscription health probe failed. Verify the configured model is Codex-supported (e.g. {RECOMMENDED_CODEX_MODEL}) or switch OpenAI to API-key mode."
    )
}

/// The source of `CODEX_MODEL_UNSUPPORTED_RE`, flags `i`.
pub const CODEX_MODEL_UNSUPPORTED_SOURCE: &str =
    r"not (?:supported when using codex|accepted by the chatgpt\/codex subscription)";

fixed!(CODEX_MODEL_UNSUPPORTED, CODEX_MODEL_UNSUPPORTED_SOURCE, "i");
fixed!(STATUS_400_404, r"\b40[04]\b", "");
fixed!(
    RAW_REJECTION,
    r"not supported when using codex|is not supported.*chatgpt|not (a )?valid model|unsupported model",
    "i"
);

/// `CODEX_MODEL_UNSUPPORTED_RE.test(message)`: the backend's phrasing or the rewritten one.
pub fn codex_model_unsupported(message: &str) -> Result<bool, JsError> {
    test(&CODEX_MODEL_UNSUPPORTED, message)
}

/// The raw upstream rejection, before the message is rewritten: a 400/404 and a rejection phrase.
pub fn is_raw_codex_model_rejection(message: &str) -> Result<bool, JsError> {
    Ok(test(&STATUS_400_404, message)? && test(&RAW_REJECTION, message)?)
}
