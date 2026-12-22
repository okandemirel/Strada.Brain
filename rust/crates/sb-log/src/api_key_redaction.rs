//! `security/api-key-redaction.ts`: one expression for the key prefixes that most often reach
//! text the model reads.

use std::sync::LazyLock;

use sb_js::jsre::{self, RegExp};
use sb_js::{JsError, JsString};

// The lookbehind keeps "sk-" inside an ordinary word ("task-...") from matching.
const API_KEY_PATTERN: &str = r"(?<![A-Za-z0-9])(?:sk-|key-|token-|api[_-]?key[=: ]+|ghp_|gho_|ghu_|ghs_|ghr_|xox[bpas]-|Bearer\s+|AKIA[0-9A-Z]{16}|-----BEGIN\s(?:RSA\s)?PRIVATE\sKEY-----|mongodb(?:\+srv)?:\/\/[^\s]+@)[a-zA-Z0-9_\-.]{10,}";
/// Prefixes that also start ordinary identifiers and prose.
const WORD_LIKE_SECRET_PREFIX: &str = r"^(?:sk-|key-|token-|api[_-]?key[=: ]+|Bearer\s+)";
/// What a generated key has and a word-joined identifier does not.
const SECRET_SHAPED_RUN: &str = r"[A-Za-z0-9]{24,}|(?=[A-Za-z0-9]*\d)[A-Za-z0-9]{16,}";

/// The expressions are fixed text: the tests fail if one is wrong.
fn regex(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

static KEY: LazyLock<RegExp> = LazyLock::new(|| regex(API_KEY_PATTERN, "gi"));
static PREFIX: LazyLock<RegExp> = LazyLock::new(|| regex(WORD_LIKE_SECRET_PREFIX, "i"));
static SHAPED: LazyLock<RegExp> = LazyLock::new(|| regex(SECRET_SHAPED_RUN, ""));

fn redacted() -> Vec<u16> {
    "[REDACTED]".encode_utf16().collect()
}

/// `redactSensitiveText`.
pub fn redact_sensitive_text(raw: &str) -> Result<String, JsError> {
    // The expression replaces whole characters, so well-formed text stays well-formed.
    Ok(redact_sensitive_text_js(&raw.into())?.to_string_lossy())
}

/// [`redact_sensitive_text`] on text that may hold lone surrogates.
pub fn redact_sensitive_text_js(raw: &JsString) -> Result<JsString, JsError> {
    let out = jsre::try_replace(raw.units(), &mut KEY.clone(), &redacted())?;
    Ok(JsString::from_units(out))
}

/// `redactSecretsInFileText`: behind a word-like prefix only what is shaped like a key is
/// redacted.
pub fn redact_secrets_in_file_text(raw: &str) -> Result<String, JsError> {
    Ok(redact_secrets_in_file_text_js(&raw.into())?.to_string_lossy())
}

/// [`redact_secrets_in_file_text`] on text that may hold lone surrogates.
pub fn redact_secrets_in_file_text_js(raw: &JsString) -> Result<JsString, JsError> {
    let mut prefix = PREFIX.clone();
    let mut shaped = SHAPED.clone();
    let mut failed = None;
    let out = jsre::try_replace_fn(raw.units(), &mut KEY.clone(), &mut |m, s| {
        let matched = m.as_slice(s);
        let mut keep = || -> Result<bool, JsError> {
            let Some(lead) = prefix.try_exec(matched)? else {
                return Ok(false);
            };
            let rest = matched
                .get(lead.as_slice(matched).len()..)
                .unwrap_or_default();
            Ok(!shaped.try_test(rest)?)
        };
        match keep() {
            Ok(true) => matched.to_vec(),
            Ok(false) => redacted(),
            Err(e) => {
                failed = Some(e);
                matched.to_vec()
            }
        }
    })?;
    failed.map_or(Ok(JsString::from_units(out)), Err)
}
