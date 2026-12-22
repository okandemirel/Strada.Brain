//! `security/secret-sanitizer.ts`: the configurable sanitizer over the pattern table.

use std::fmt;
use std::sync::LazyLock;

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};

use crate::logger::{self, NotInitialized};
use crate::secret_patterns::{self, MAX_OUTPUT_LENGTH, apply_one, cap, emit_sanitization_event};
pub use crate::secret_patterns::{
    Redaction, SanitizationStats, SanitizeResult, SecretPattern, default_secret_patterns,
    set_sanitization_callback,
};

/// The depth at which `sanitize_secrets_deep` gives up, as Node's stack does.

#[derive(Clone, Default)]
pub struct SanitizeOptions {
    pub additional_patterns: Vec<SecretPattern>,
    pub exclude_patterns: Vec<String>,
    /// [`MAX_OUTPUT_LENGTH`] when not given.
    pub max_length: Option<f64>,
    /// Logs each pattern that matches, which needs a created logger.
    pub debug: bool,
}

#[derive(Debug)]
pub enum SanitizeError {
    Regex(JsError),
    Logger(NotInitialized),
}

impl fmt::Display for SanitizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SanitizeError::Regex(e) => f.write_str(&e.message),
            SanitizeError::Logger(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SanitizeError {}

impl From<JsError> for SanitizeError {
    fn from(e: JsError) -> Self {
        SanitizeError::Regex(e)
    }
}

pub struct SecretSanitizer {
    patterns: Vec<SecretPattern>,
    max_length: f64,
    debug: bool,
}

impl Default for SecretSanitizer {
    fn default() -> Self {
        Self::new(SanitizeOptions::default())
    }
}

impl SecretSanitizer {
    pub fn new(options: SanitizeOptions) -> Self {
        let mut patterns: Vec<SecretPattern> = default_secret_patterns()
            .iter()
            .filter(|p| !options.exclude_patterns.contains(&p.name))
            .cloned()
            .collect();
        patterns.extend(options.additional_patterns);
        Self {
            patterns,
            max_length: options.max_length.unwrap_or(MAX_OUTPUT_LENGTH),
            debug: options.debug,
        }
    }

    /// Unlike `apply_secret_patterns`, `bytes_removed` counts no pattern below zero and the
    /// marker not at all.
    pub fn sanitize(&self, content: impl Into<JsString>) -> Result<SanitizeResult, SanitizeError> {
        let mut stats = SanitizationStats::default();
        let mut result = content.into().into_units();
        let mut bytes_removed = 0_i64;
        let original_length = result.len();

        for pattern in &self.patterns {
            let Some((count, replaced)) = apply_one(pattern, &result)? else {
                continue;
            };
            stats.total_matches += count;
            stats
                .matches_by_pattern
                .insert(pattern.name.as_str(), count as f64);
            if self.debug {
                // The original logs before it replaces; nothing observes the order.
                let message = format!(
                    "[SecretSanitizer] Matched {}: {count} occurrence(s)",
                    pattern.name
                );
                logger::get_logger()
                    .map_err(SanitizeError::Logger)?
                    .info(message.as_str(), None)?;
            }
            bytes_removed += (result.len() as i64 - replaced.len() as i64).max(0);
            result = replaced;
        }

        stats.bytes_removed = bytes_removed;
        let length_before_truncation = result.len();
        if cap(&mut result, self.max_length) {
            stats.bytes_removed += (length_before_truncation as f64 - self.max_length) as i64;
        }

        Ok(SanitizeResult {
            content: JsString::from_units(result),
            was_sanitized: stats.total_matches > 0 || original_length as f64 > self.max_length,
            stats,
        })
    }

    pub fn contains_secrets(&self, content: impl Into<JsString>) -> Result<bool, JsError> {
        let content = content.into();
        for pattern in &self.patterns {
            let mut re = pattern.pattern.clone();
            re.last_index = 0;
            if re.try_test(content.units())? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn get_active_patterns(&self) -> Vec<&str> {
        self.patterns.iter().map(|p| p.name.as_str()).collect()
    }
}

/// `sanitizeError`, given the error's message (or `String(error)`).
pub fn sanitize_error(message: impl Into<JsString>) -> Result<JsString, JsError> {
    secret_patterns::sanitize_secrets(message)
}

/// `sanitizeSecrets(content, options)`; without options it is
/// [`crate::secret_patterns::sanitize_secrets`].
pub fn sanitize_secrets_with(
    content: impl Into<JsString>,
    options: SanitizeOptions,
) -> Result<JsString, SanitizeError> {
    let result = SecretSanitizer::new(options).sanitize(content)?;
    emit_sanitization_event(result.stats.total_matches);
    Ok(result.content)
}

/// `hasSecrets`.
pub fn has_secrets(content: impl Into<JsString>) -> Result<bool, JsError> {
    static GLOBAL: LazyLock<SecretSanitizer> = LazyLock::new(SecretSanitizer::default);
    GLOBAL.contains_secrets(content)
}

/// `sanitizeSecretsDeep`: every string value through `sanitize_secrets`, cut and all; keys as
/// they are.
pub fn sanitize_secrets_deep(value: &Value) -> Result<Value, JsError> {
    walk(
        value,
        &mut sb_js::DepthGuard::new(secret_patterns::MAX_DEEP_DEPTH),
    )
}

fn walk(value: &Value, depth: &mut sb_js::DepthGuard) -> Result<Value, JsError> {
    Ok(match value {
        Value::String(s) => Value::String(secret_patterns::sanitize_secrets(s.clone())?),
        Value::Array(items) => depth.enter(|depth| {
            depth.enter(|depth| {
                items
                    .iter()
                    .map(|item| walk(item, depth))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Value::Array)
            })
        })???,
        Value::Object(object) => depth.enter(|depth| {
            let mut out = Object::new();
            for (k, v) in object.iter() {
                let v = walk(v, depth)?;
                // `out["__proto__"] = v` sets the prototype and adds no property.
                if *k != "__proto__" {
                    out.insert(k.clone(), v);
                }
            }
            Ok::<_, JsError>(Value::Object(out))
        })??,
        other => other.clone(),
    })
}

/// `createSanitizationReport`, as the object the original returns.
pub fn create_sanitization_report(results: &[SanitizeResult], context: &str) -> Value {
    let mut patterns_hit: Vec<JsString> = Vec::new();
    let mut total_matches = 0_usize;
    let mut total_bytes_removed = 0_i64;

    for result in results {
        total_matches += result.stats.total_matches;
        total_bytes_removed += result.stats.bytes_removed;
        for name in result.stats.matches_by_pattern.keys() {
            if !patterns_hit.contains(name) {
                patterns_hit.push(name.clone());
            }
        }
    }
    let sanitized = results.iter().filter(|r| r.was_sanitized).count();

    Value::Object(
        [
            ("context", Value::from(context)),
            ("totalOperations", Value::from(results.len() as f64)),
            ("totalMatches", Value::from(total_matches as f64)),
            ("totalBytesRemoved", Value::from(total_bytes_removed as f64)),
            ("uniquePatternsHit", Value::from(patterns_hit)),
            // NaN for no results.
            (
                "sanitizationRate",
                Value::from(sanitized as f64 / results.len() as f64),
            ),
        ]
        .into_iter()
        .collect(),
    )
}
