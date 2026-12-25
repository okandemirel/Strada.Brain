//! The profile attribute lines of the system prompt.

use sb_js::json::Value;
use sb_js::{ErrorKind, JsError, JsString};
use sb_memory::memory::unified::user_profile_store::UserProfile;

use super::sanitize_preference_text;
use crate::js;

/// What the prompt reads of a profile.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileView {
    pub display_name: Option<JsString>,
    pub language: String,
    pub active_persona: String,
    /// The stored preferences: an object, unless something else wrote the row.
    pub preferences: Value,
    pub context_summary: Option<JsString>,
}

impl From<&UserProfile> for ProfileView {
    fn from(profile: &UserProfile) -> Self {
        ProfileView {
            display_name: profile.display_name.as_deref().map(JsString::from),
            language: profile.language.clone(),
            active_persona: profile.active_persona.clone(),
            preferences: profile.preferences.clone(),
            context_summary: profile.context_summary.as_deref().map(JsString::from),
        }
    }
}

/// `preferences[key]`.
fn member<'a>(preferences: &'a Value, key: &str) -> Result<Option<&'a Value>, JsError> {
    match preferences {
        Value::Null | Value::Undefined => {
            let what = if matches!(preferences, Value::Null) {
                "null"
            } else {
                "undefined"
            };
            Err(JsError {
                kind: ErrorKind::TypeError,
                message: format!("Cannot read properties of {what} (reading '{key}')"),
            })
        }
        other => Ok(other.get(key)),
    }
}

pub fn get_string_preference(
    preferences: &Value,
    key: &str,
    max_length: i64,
) -> Result<Option<JsString>, JsError> {
    let Some(Value::String(value)) = member(preferences, key)? else {
        return Ok(None);
    };
    let sanitized = sanitize_preference_text(value, max_length)?;
    Ok((!sanitized.is_empty()).then_some(sanitized))
}

pub fn get_boolean_preference(preferences: &Value, key: &str) -> Result<Option<bool>, JsError> {
    Ok(member(preferences, key)?.and_then(Value::as_bool))
}

/// The attribute lines of a profile.
pub fn build_profile_parts(profile: &ProfileView) -> Result<Vec<JsString>, JsError> {
    let line = |prefix: &str, text: &JsString, suffix: &str| {
        js::concat(&[&js::units(prefix), text.units(), &js::units(suffix)])
    };
    let preferences = &profile.preferences;
    let mut parts = Vec::new();
    if let Some(name) = profile.display_name.as_ref().filter(|n| !n.is_empty()) {
        parts.push(line("Name: ", name, ""));
    }
    parts.push(format!("Language: {}", profile.language).into());
    if profile.active_persona != "default" {
        parts.push(format!("Active Persona Profile: {}", profile.active_persona).into());
    }
    let settings: [(&str, i64, &str, &str); 7] = [
        (
            "assistantName",
            80,
            "Assistant Identity: When referring to yourself, use the name \"",
            "\".",
        ),
        (
            "assistantPersona",
            120,
            "Assistant Persona Preference: ",
            "",
        ),
        (
            "assistantPersonality",
            180,
            "Assistant Personality Preference: ",
            "",
        ),
        ("communicationStyle", 60, "Reply Style: ", ""),
        ("verbosity", 40, "Detail Level: ", ""),
        ("responseFormat", 80, "Response Format Preference: ", ""),
        (
            "responseFormatInstruction",
            220,
            "Response Format Instruction: ",
            "",
        ),
    ];
    for (key, max, prefix, suffix) in settings {
        if let Some(value) = get_string_preference(preferences, key, max)? {
            parts.push(line(prefix, &value, suffix));
        }
    }
    if get_boolean_preference(preferences, "ultrathinkMode")? == Some(true) {
        parts.push(
            "Reasoning Mode: Use extra-careful, multi-step internal reasoning before answering."
                .into(),
        );
    }
    Ok(parts)
}
