//! `security/secret-patterns.ts`: the pattern table and the redaction over it.
//!
//! Every function can return the `RangeError` V8 throws when a pattern runs out of
//! backtracking stack, which multi-megabyte text does.

use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use sb_js::json::{self, Object, Value};
use sb_js::jsre::{self, MatchResult, RegExp};
use sb_js::{DepthGuard, JsError, JsString};

/// The length `sanitize_secrets` cuts at.
pub const MAX_OUTPUT_LENGTH: f64 = 8192.0;
const TRUNCATION_MARKER: &str = "\n... (truncated)";
/// Where Node's stack ends on the deep walks: 3,125 nested objects, or half as many arrays.
pub(crate) const MAX_DEEP_DEPTH: usize = 3125;

/// A replacer function: the matched text to the text that takes its place.
pub type RedactFn = Arc<dyn Fn(&[u16]) -> Vec<u16> + Send + Sync>;

#[derive(Clone)]
pub enum Redaction {
    /// A replacement string: `$1` and the like are read.
    Template(Vec<u16>),
    /// A function of the match: what it returns is taken as it is.
    Function(RedactFn),
}

impl Redaction {
    pub fn template(text: &str) -> Self {
        Redaction::Template(text.encode_utf16().collect())
    }
}

#[derive(Clone)]
pub struct SecretPattern {
    pub name: String,
    pub pattern: RegExp,
    pub redaction: Redaction,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SanitizationStats {
    pub total_matches: usize,
    /// Pattern name to count, in the order the patterns matched.
    pub matches_by_pattern: Object,
    /// Negative where the markers are longer than what they replace; a fraction or infinite
    /// where the length to cut at is.
    pub bytes_removed: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SanitizeResult {
    pub content: JsString,
    pub was_sanitized: bool,
    pub stats: SanitizationStats,
}

impl SanitizationStats {
    pub(crate) fn add(&mut self, name: &str, count: usize) {
        self.total_matches += count;
        // Writing a number to `__proto__` sets nothing.
        if name != "__proto__" {
            self.matches_by_pattern.insert(name, count as f64);
        }
    }

    /// The object the original returns.
    pub fn to_value(&self) -> Value {
        Value::Object(
            [
                ("totalMatches", Value::from(self.total_matches as f64)),
                (
                    "matchesByPattern",
                    Value::Object(self.matches_by_pattern.clone()),
                ),
                ("bytesRemoved", Value::from(self.bytes_removed)),
            ]
            .into_iter()
            .collect(),
        )
    }
}

impl SanitizeResult {
    pub fn to_value(&self) -> Value {
        Value::Object(
            [
                ("content", Value::String(self.content.clone())),
                ("wasSanitized", Value::Bool(self.was_sanitized)),
                ("stats", self.stats.to_value()),
            ]
            .into_iter()
            .collect(),
        )
    }
}

// ─── The table ───────────────────────────────────────────────────────────────

const MIN_KEY_LENGTH: u32 = 20;

/// A source and flags of the table. The table is fixed text: `every_pattern_of_the_table_compiles`
/// fails if one is wrong.
fn regexp(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a pattern of the table does not compile: {source}: {}",
            e.message
        ),
    }
}

fn key_pattern(prefix: &str, suffix: &str) -> RegExp {
    regexp(
        &format!("(?<![A-Za-z0-9]){prefix}[a-zA-Z0-9_{suffix}]{{{MIN_KEY_LENGTH},}}"),
        "g",
    )
}

fn env_pattern(keys: &[&str]) -> RegExp {
    let keys = keys.join("|");
    regexp(
        &format!(r#"(?:{keys})["']?\s*[:=]\s*["']?[a-zA-Z0-9_\-\/+=]{{{MIN_KEY_LENGTH},}}["']?"#),
        "gi",
    )
}

/// An unquoted value that is called at once is code, not a credential.
fn assigned_secret_pattern(keys: &[&str]) -> RegExp {
    let keys = keys.join("|");
    let n = MIN_KEY_LENGTH;
    regexp(
        &format!(
            r#"(?:{keys})["']?\s*[:=]\s*(?:["'][a-zA-Z0-9_\-\/+=]{{{n},}}["']?|[a-zA-Z0-9_\-\/+=]{{{n},}}(?![a-zA-Z0-9_\-\/+=(]))"#
        ),
        "gi",
    )
}

/// `match.match(/^(\w+:\/\/)[^:]+:.*(@[^@]+)$/)`: the scheme and host stay.
fn database_url(found: &[u16]) -> Vec<u16> {
    static PARTS: LazyLock<RegExp> = LazyLock::new(|| regexp(r"^(\w+:\/\/)[^:]+:.*(@[^@]+)$", ""));
    let mut parts = PARTS.clone();
    let kept = parts.try_exec(found).ok().flatten().and_then(|m| {
        let scheme = m.group(found, 1)?;
        let host = m.group(found, 2)?;
        Some(
            scheme
                .iter()
                .copied()
                .chain("[REDACTED_CREDENTIALS]".encode_utf16())
                .chain(host.iter().copied())
                .collect(),
        )
    });
    kept.unwrap_or_else(|| "[REDACTED_DATABASE_URL]".encode_utf16().collect())
}

fn table() -> Vec<SecretPattern> {
    let entry = |name: &str, pattern: RegExp, redaction: &str| SecretPattern {
        name: name.to_owned(),
        pattern,
        redaction: Redaction::template(redaction),
    };
    let literal = |name: &str, source: &str, flags: &str, redaction: &str| {
        entry(name, regexp(source, flags), redaction)
    };
    vec![
        // API keys, the most specific first.
        entry(
            "openai_project_key",
            key_pattern("sk-proj-", r"\-"),
            "[REDACTED_OPENAI_PROJECT_KEY]",
        ),
        entry(
            "openai_api_key",
            key_pattern("sk-", r"\-"),
            "[REDACTED_OPENAI_KEY]",
        ),
        entry(
            "opencode_api_key",
            key_pattern("oc_sk_", r"\-"),
            "[REDACTED_OPENCODE_KEY]",
        ),
        literal(
            "github_token",
            r"gh[pousr]_[a-zA-Z0-9]{20,}",
            "g",
            "[REDACTED_GITHUB_TOKEN]",
        ),
        literal(
            "github_pat",
            r"github_pat_[a-zA-Z0-9]{20,}_[a-zA-Z0-9]{20,}",
            "g",
            "[REDACTED_GITHUB_PAT]",
        ),
        literal(
            "slack_token",
            r"xox[bpas]-[a-zA-Z0-9-]{10,}",
            "g",
            "[REDACTED_SLACK_TOKEN]",
        ),
        literal(
            "aws_access_key",
            r"AKIA[0-9A-Z]{16}",
            "g",
            "[REDACTED_AWS_KEY]",
        ),
        literal(
            "discord_token",
            r"(?<![\w.-])[MNO](?=[A-Za-z\d]{0,80}\d)[A-Za-z\d]{20,}\.[\w-]{6}\.[\w-]{20,}",
            "g",
            "[REDACTED_DISCORD_TOKEN]",
        ),
        literal(
            "telegram_token",
            r"\d{8,10}:[a-zA-Z0-9_-]{20,}",
            "g",
            "[REDACTED_TELEGRAM_TOKEN]",
        ),
        literal(
            "anthropic_api_key",
            r"sk-ant-api03-[a-zA-Z0-9_\-]{20,}",
            "g",
            "[REDACTED_ANTHROPIC_KEY]",
        ),
        literal(
            "groq_api_key",
            r"gsk_[a-zA-Z0-9]{20,}",
            "g",
            "[REDACTED_GROQ_KEY]",
        ),
        literal(
            "gcp_api_key",
            r"AIza[0-9A-Za-z_\-]{35}",
            "g",
            "[REDACTED_GCP_KEY]",
        ),
        literal(
            "azure_key",
            r#"(?:AZURE_[A-Z_]*KEY|azure[_-](?:storage|api|subscription)[_-]key)["']?\s*[:=]\s*["']?[a-zA-Z0-9+/=]{20,}["']?"#,
            "gi",
            "[REDACTED_AZURE_KEY]",
        ),
        literal(
            "whatsapp_token",
            r"EAA[a-zA-Z0-9]{20,}",
            "g",
            "[REDACTED_META_TOKEN]",
        ),
        literal(
            "firebase_private_key_id",
            r#""private_key_id"\s*:\s*"[a-f0-9]{40}""#,
            "g",
            r#""private_key_id": "[REDACTED]""#,
        ),
        literal(
            "firebase_client_email",
            r#""client_email"\s*:\s*"[^"]*@[^"]*\.iam\.gserviceaccount\.com""#,
            "g",
            r#""client_email": "[REDACTED]""#,
        ),
        literal(
            "jwt_token",
            r"eyJ[a-zA-Z0-9_-]*\.eyJ[a-zA-Z0-9_-]*\.[a-zA-Z0-9_-]*",
            "g",
            "[REDACTED_JWT]",
        ),
        // Auth headers.
        literal(
            "bearer_token",
            r"Bearer\s+[a-zA-Z0-9_\-\.]{20,}",
            "gi",
            "Bearer [REDACTED]",
        ),
        literal(
            "basic_auth",
            r"Basic\s+[a-zA-Z0-9+/]{20,}={0,2}",
            "gi",
            "Basic [REDACTED]",
        ),
        // URLs and connections.
        literal(
            "slack_webhook",
            r"https:\/\/hooks\.slack\.com\/services\/T[a-zA-Z0-9]+\/B[a-zA-Z0-9]+\/[a-zA-Z0-9]+",
            "g",
            "[REDACTED_SLACK_WEBHOOK]",
        ),
        SecretPattern {
            name: "database_url".to_owned(),
            pattern: regexp(
                r"(?:postgres|mysql|mongodb|redis):\/\/[^:\s/]+:\S*@[^/\s@]+",
                "gi",
            ),
            redaction: Redaction::Function(Arc::new(database_url)),
        },
        // Credentials.
        entry(
            "aws_secret_key",
            env_pattern(&["aws_secret", "aws_secret_access_key"]),
            "[REDACTED_AWS_SECRET]",
        ),
        literal(
            "private_key",
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|$)",
            "g",
            "[REDACTED_PRIVATE_KEY]",
        ),
        literal(
            "connection_password",
            r"(?:password|pwd)=([^;\s&]{4,})",
            "gi",
            "password=[REDACTED]",
        ),
        // Generic patterns, the lowest priority.
        entry(
            "api_key",
            env_pattern(&["api_key", "apikey", "api_secret"]),
            "[REDACTED_API_KEY]",
        ),
        literal(
            "env_value",
            r"^([A-Z_][A-Z0-9_]*)=(.+)$",
            "gm",
            "$1=[REDACTED]",
        ),
        entry(
            "secret_value",
            assigned_secret_pattern(&["secret", "token", "password", "key"]),
            "[REDACTED_SECRET]",
        ),
    ]
}

/// `DEFAULT_SECRET_PATTERNS`.
pub fn default_secret_patterns() -> &'static [SecretPattern] {
    static TABLE: LazyLock<Vec<SecretPattern>> = LazyLock::new(table);
    &TABLE
}

// ─── The core ────────────────────────────────────────────────────────────────

/// `content.match(pattern)`: every match with `g`; without it the first match and its groups
/// are what the array holds.
fn match_count(re: &mut RegExp, content: &[u16]) -> Result<usize, JsError> {
    Ok(match jsre::try_match(content, re)? {
        None => 0,
        Some(MatchResult::All(found)) => found.len(),
        Some(MatchResult::Single(_)) => 1 + re.capture_count(),
    })
}

/// One pattern over `content`: how many matches, and the text with them replaced.
pub(crate) fn apply_one(
    pattern: &SecretPattern,
    content: &[u16],
) -> Result<Option<(usize, Vec<u16>)>, JsError> {
    // One object for the count and the replacement, as in the original: a sticky pattern that
    // is not global replaces from where the count left `lastIndex`.
    let mut re = pattern.pattern.clone();
    re.last_index = 0;
    let count = match_count(&mut re, content)?;
    if count == 0 {
        return Ok(None);
    }
    let out = match &pattern.redaction {
        Redaction::Template(template) => jsre::try_replace(content, &mut re, template)?,
        Redaction::Function(f) => {
            jsre::try_replace_fn(content, &mut re, &mut |m, s| f(m.as_slice(s)))?
        }
    };
    Ok(Some((count, out)))
}

/// `result.substring(0, maxLength) + marker` when longer than `max_length`.
pub(crate) fn cap(content: &mut Vec<u16>, max_length: f64) -> bool {
    if (content.len() as f64) <= max_length || max_length.is_nan() {
        return false;
    }
    // A negative or fractional length, as `substring` reads it.
    content.truncate(max_length.max(0.0) as usize);
    content.extend(TRUNCATION_MARKER.encode_utf16());
    true
}

/// `applySecretPatterns`.
pub fn apply_secret_patterns(
    content: &JsString,
    patterns: &[SecretPattern],
    max_length: f64,
) -> Result<SanitizeResult, JsError> {
    let mut stats = SanitizationStats::default();
    let mut result = content.units().to_vec();
    let original_length = result.len();

    for pattern in patterns {
        if let Some((count, replaced)) = apply_one(pattern, &result)? {
            stats.add(&pattern.name, count);
            result = replaced;
        }
    }

    stats.bytes_removed = original_length as f64 - result.len() as f64;
    if cap(&mut result, max_length) {
        stats.bytes_removed += TRUNCATION_MARKER.encode_utf16().count() as f64;
    }

    Ok(SanitizeResult {
        content: JsString::from_units(result),
        was_sanitized: stats.total_matches > 0 || original_length as f64 > max_length,
        stats,
    })
}

// ─── The event ───────────────────────────────────────────────────────────────

type Callback = Arc<dyn Fn(usize) + Send + Sync>;

static ON_SANITIZED: RwLock<Option<Callback>> = RwLock::new(None);

/// `setSanitizationCallback`.
pub fn set_sanitization_callback(callback: Option<Callback>) {
    *ON_SANITIZED.write().unwrap_or_else(PoisonError::into_inner) = callback;
}

/// Fires the callback when something was redacted.
pub fn emit_sanitization_event(count: usize) {
    if count == 0 {
        return;
    }
    // Cloned out so that a callback may itself register or redact.
    let callback = ON_SANITIZED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(callback) = callback {
        callback(count);
    }
}

// ─── The entry points ────────────────────────────────────────────────────────

/// `sanitizeSecrets`: the default table, cut at [`MAX_OUTPUT_LENGTH`]. The cut can split a
/// surrogate pair, hence a [`JsString`].
pub fn sanitize_secrets(content: impl Into<JsString>) -> Result<JsString, JsError> {
    let result = apply_secret_patterns(
        &content.into(),
        default_secret_patterns(),
        MAX_OUTPUT_LENGTH,
    )?;
    emit_sanitization_event(result.stats.total_matches);
    Ok(result.content)
}

/// [`sanitize_secrets`] without the event.
pub fn sanitize_secrets_quiet(content: impl Into<JsString>) -> Result<JsString, JsError> {
    apply_secret_patterns(
        &content.into(),
        default_secret_patterns(),
        MAX_OUTPUT_LENGTH,
    )
    .map(|r| r.content)
}

/// `redactSecrets`: never cuts. For stored text.
pub fn redact_secrets(content: &str) -> Result<String, JsError> {
    // The table replaces whole characters, so well-formed text stays well-formed.
    Ok(redact_secrets_js(&content.into())?.to_string_lossy())
}

/// [`redact_secrets`] on text that may hold lone surrogates.
pub fn redact_secrets_js(content: &JsString) -> Result<JsString, JsError> {
    let result = apply_secret_patterns(content, default_secret_patterns(), f64::INFINITY)?;
    emit_sanitization_event(result.stats.total_matches);
    Ok(result.content)
}

/// `redactSecretsDeep`: every string and key redacted, the shape kept. A value that is a
/// `Date` or has a `toJSON` in the original comes here already converted, and an owned value
/// has no cycles or shared parts to mark `[Circular]`.
pub fn redact_secrets_deep(value: &Value) -> Result<Value, JsError> {
    redact_node(value, None, &mut DepthGuard::new(MAX_DEEP_DEPTH))
}

/// `JSON.stringify(redactSecretsDeep(value))`: no text for `undefined`.
pub fn stringify_redacted(value: &Value) -> Result<Option<String>, JsError> {
    match redact_secrets_deep(value)? {
        Value::Undefined => Ok(None),
        redacted => json::stringify(&redacted).map(Some),
    }
}

fn redact_node(
    value: &Value,
    key: Option<&JsString>,
    depth: &mut DepthGuard,
) -> Result<Value, JsError> {
    Ok(match value {
        Value::String(s) => Value::String(redact_leaf(s, key)?),
        // An array costs two levels: its `map` callback is a frame of its own.
        Value::Array(items) => depth.enter(|depth| {
            depth.enter(|depth| {
                items
                    .iter()
                    .map(|item| redact_node(item, None, depth))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Value::Array)
            })
        })???,
        Value::Object(object) => depth.enter(|depth| {
            let mut out = Object::new();
            for (k, v) in object.iter() {
                // A key can carry a secret too.
                let safe_key = redact_secrets_js(k)?;
                let redacted = redact_node(v, Some(&safe_key), depth)?;
                out.insert(safe_key, redacted);
            }
            Ok::<_, JsError>(Value::Object(out))
        })??,
        other => other.clone(),
    })
}

/// A property's key is part of the evidence: the value is also checked as `"key":"value"`.
fn redact_leaf(value: &JsString, key: Option<&JsString>) -> Result<JsString, JsError> {
    let redacted = redact_secrets_js(value)?;
    let Some(key) = key else {
        return Ok(redacted);
    };
    if redacted != *value {
        return Ok(redacted);
    }
    let mut pair = JsString::from(json::stringify(&Value::String(key.clone()))?);
    pair.push_str(":");
    pair.push_str(&json::stringify(&Value::String(value.clone()))?);
    let probe = apply_secret_patterns(&pair, default_secret_patterns(), f64::INFINITY)?;
    if probe.stats.total_matches == 0 {
        return Ok(value.clone());
    }
    emit_sanitization_event(probe.stats.total_matches);
    Ok("[REDACTED_SECRET]".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_pattern_of_the_table_compiles() {
        assert_eq!(super::default_secret_patterns().len(), 27);
    }
}
