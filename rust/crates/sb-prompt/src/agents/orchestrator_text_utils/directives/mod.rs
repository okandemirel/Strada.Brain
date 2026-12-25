//! The directives a message gives in natural language.

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_log::api_key_redaction::redact_sensitive_text_js;

use crate::js;

pub mod autonomy;
pub mod persona;
pub mod reply_prefs;
pub mod user_name;

const NATURAL_LANGUAGE_AUTONOMOUS_HOURS: f64 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutonomousMode {
    pub enabled: bool,
    pub expires_at: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NaturalLanguageDirectiveUpdates {
    pub language: Option<String>,
    pub display_name: Option<JsString>,
    pub active_persona: Option<String>,
    pub preferences: Option<Object>,
    pub autonomous_mode: Option<AutonomousMode>,
}

/// The stored profile as far as the directives look at it.
#[derive(Clone, Debug, PartialEq)]
pub struct DirectiveProfile {
    pub display_name: Option<JsString>,
    /// The stored preferences: an object, unless something else wrote the row.
    pub preferences: Value,
}

pub fn sanitize_preference_text(raw: &JsString, max_length: i64) -> Result<JsString, JsError> {
    let text = redact_sensitive_text_js(raw)?;
    let text = js::replace(&js::re(r"[*\[\]()#`>!\\<&]", "g")?, &text, " ")?;
    let text = js::replace(&js::re(r"[\r\n]+", "g")?, &text, " ")?;
    let text = js::replace(&js::re(r"\s+", "g")?, &text, " ")?;
    Ok(js::trim(&text).slice(0, Some(max_length)))
}

/// The first clause of a captured directive, without quotes and filler.
pub fn trim_directive_tail(raw: &JsString) -> Result<JsString, JsError> {
    let first_line = js::split_first(&js::re(r"[\r\n]", "u")?, raw)?;
    let first_sentence = js::split_first(&js::re("[.!?]", "u")?, &first_line)?;
    let clause = js::split_first(
        &js::re(r"\s+(?:ve|and|ama|but|lütfen|please|çünkü|because)\b", "iu")?,
        &first_sentence,
    )?;
    let clause = js::replace(&js::re(r#"["“”'`]+"#, "g")?, &clause, "")?;
    let clause = js::replace(&js::re("[.,!?;:]+$", "g")?, &clause, "")?;
    let clause = js::replace(&js::re(r"\b(?:olsun|olacak|be|is)\s*$", "iu")?, &clause, "")?;
    let clause = js::replace(&js::re(r"\b(?:gibi|like)\s*$", "iu")?, &clause, "")?;
    Ok(js::trim(&clause))
}

/// The whole text, then each of its sentences.
fn build_directive_segments(text: &JsString) -> Result<Vec<JsString>, JsError> {
    let mut segments = vec![text.clone()];
    segments.extend(
        js::split(&js::re(r"[\r\n.!?]+", "u")?, text)?
            .iter()
            .map(js::trim)
            .filter(|s| !s.is_empty()),
    );
    Ok(segments)
}

/// `{ ...preferences }`: what a spread copies from a value that is not an object.
fn spread(preferences: Option<&Value>) -> Object {
    let mut out = Object::new();
    match preferences {
        Some(Value::Object(object)) => return object.clone(),
        Some(Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                out.insert(i.to_string().as_str(), item.clone());
            }
        }
        Some(Value::String(text)) => {
            for (i, &unit) in text.units().iter().enumerate() {
                let unit = JsString::from_units(vec![unit]);
                out.insert(i.to_string().as_str(), Value::String(unit));
            }
        }
        _ => {}
    }
    out
}

/// What a prompt changes of the sender's profile. `now_ms` is `Date.now()` when not given.
pub fn extract_natural_language_directive_updates(
    latest_profile: Option<&DirectiveProfile>,
    prompt: &JsString,
    available_personas: Option<&[JsString]>,
    now_ms: Option<f64>,
    autonomous_hours: Option<f64>,
) -> Result<NaturalLanguageDirectiveUpdates, JsError> {
    let mut updates = NaturalLanguageDirectiveUpdates::default();
    let trimmed = js::trim(prompt);
    let window_ms = autonomous_hours.unwrap_or(NATURAL_LANGUAGE_AUTONOMOUS_HOURS) * 3_600_000.0;

    updates.language = super::language::detect_language_from_text(prompt)?.map(str::to_owned);
    updates.display_name = user_name::user_display_name(latest_profile, &trimmed)?;

    let mut preferences = Object::new();

    if let Some(name) = user_name::assistant_name(&trimmed)? {
        preferences.insert("assistantName", Value::String(name));
    }
    if let Some(persona) = persona::detect_assistant_persona_preference(&trimmed)? {
        preferences.insert("assistantPersona", Value::String(persona));
    }
    if let Some(personality) = persona::detect_assistant_personality_preference(&trimmed)? {
        preferences.insert("assistantPersonality", Value::String(personality));
    }

    reply_prefs::reply_preferences(&trimmed, &mut preferences)?;

    updates.autonomous_mode = if autonomy::is_autonomy_disable_directive(&trimmed)? {
        Some(AutonomousMode {
            enabled: false,
            expires_at: None,
        })
    } else if autonomy::is_autonomy_enable_directive(&trimmed)? {
        Some(AutonomousMode {
            enabled: true,
            expires_at: Some(now_ms.unwrap_or_else(sb_rt::date_now) + window_ms),
        })
    } else {
        None
    };

    updates.active_persona = persona::detect_active_persona_preference(
        &trimmed,
        available_personas.unwrap_or_default(),
    )?
    .map(|p| p.to_string_lossy());

    if !preferences.is_empty() {
        let mut merged = spread(
            latest_profile
                .map(|p| &p.preferences)
                .filter(|p| !matches!(p, Value::Null | Value::Undefined)),
        );
        for (key, value) in preferences.iter() {
            merged.insert(key.clone(), value.clone());
        }
        updates.preferences = Some(merged);
    }

    Ok(updates)
}
