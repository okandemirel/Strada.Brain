//! How a message asks to be answered.

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};

use super::sanitize_preference_text;
use crate::js;

const CUSTOM_FORMAT: &str = r"(?:(?:şu|su|this|following)\s+format(?:ta)?(?:\s+(?:cevap\s+ver|reply|respond))?|(?:cevap|yanıt|reply|respond)(?:ların|ler?n)?\s*(?:şöyle|like\s+this|in\s+this\s+format))(?:\s+ol(?:sun|malı|acak))?\s*[:\-]?\s*(.+)$";
const ULTRATHINK_ENABLE: &str = r"(?:\bultrathink\b|\bultra\s+think\b|\bdeep(?:er)?\s+think(?:ing)?\b|\bderin\s+düş(?:ün|un)\b|\bçok\s+derin\s+düş(?:ün|un)\b)";
const ULTRATHINK_DISABLE: &str = r"(?:\bultrathink\b|\bultra\s+think\b).*\b(?:kapat|kapa|disable|turn\s+off|off|devre\s+dışı|devre\s+disi)\b";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResponseFormatPreference {
    pub format: Option<&'static str>,
    pub instruction: Option<JsString>,
}

fn has(source: &'static str, text: &JsString) -> Result<bool, JsError> {
    js::test(&js::re(source, "iu")?, text)
}

pub fn detect_verbosity_preference(text: &JsString) -> Result<Option<&'static str>, JsError> {
    let intent = has(
        r"\b(cevap|yanıt|yaz|reply|respond|answer|açıkla|acikla|anlat|explain)\b",
        text,
    )?;
    if has(r"\b(kısa|kisa|brief|concise|short)\b", text)?
        && has(
            r"\b(cevap|yanıt|yaz|reply|respond|answer|açıkla|acikla)\b",
            text,
        )?
    {
        return Ok(Some("brief"));
    }
    if intent
        && has(
            r"\b(detaylı|detayli|ayrıntılı|ayrintili|thorough|detailed|long-form|deep-dive)\b",
            text,
        )?
    {
        return Ok(Some("detailed"));
    }
    if intent && has(r"\b(orta|normal|balanced|moderate)\b", text)? {
        return Ok(Some("moderate"));
    }
    Ok(None)
}

pub fn detect_communication_style_preference(
    text: &JsString,
) -> Result<Option<&'static str>, JsError> {
    if !has(
        r"\b(cevap|yanıt|reply|respond|answer|üslup|uslup|ton|tone|style)\b",
        text,
    )? {
        return Ok(None);
    }
    Ok(if has(r"\b(resmi|formal)\b", text)? {
        Some("formal")
    } else if has(r"\b(samimi|gündelik|gundelik|casual|friendly)\b", text)? {
        Some("casual")
    } else if has(r"\b(minimal|yalın|yalin|plain|minimalist)\b", text)? {
        Some("minimal")
    } else {
        None
    })
}

fn first_sentence(text: &JsString) -> Result<JsString, JsError> {
    js::split_first(&js::re("[.!?]", "u")?, text)
}

pub fn detect_response_format_preference(
    text: &JsString,
) -> Result<ResponseFormatPreference, JsError> {
    let instruction = match js::group1(&js::re(CUSTOM_FORMAT, "iu")?, text)? {
        Some(custom) => Some(sanitize_preference_text(&first_sentence(&custom)?, 220)?),
        None => None,
    };
    let given = instruction.as_ref().is_some_and(|i| !i.is_empty());
    let intent = has(r"\b(cevap|yanıt|reply|respond|answer|format)\b", text)? || given;

    let formats: [(&'static str, &'static str); 4] = [
        (r"\bjson\b", "json"),
        (
            r"\b(madde\s+madde|bullet\s+points?|bullets?)\b",
            "bullet points",
        ),
        (r"\b(tablo|table)\b", "table"),
        (
            r"\b(tek\s+paragraf|single\s+paragraph)\b",
            "single paragraph",
        ),
    ];
    for (source, format) in formats {
        if intent && has(source, text)? {
            return Ok(ResponseFormatPreference {
                format: Some(format),
                instruction,
            });
        }
    }
    Ok(ResponseFormatPreference {
        format: None,
        instruction: instruction.filter(|_| given),
    })
}

fn set(preferences: &mut Object, key: &str, value: impl Into<JsString>) {
    preferences.insert(key, Value::String(value.into()));
}

/// The reply settings of a trimmed message, added to `preferences`.
pub(super) fn reply_preferences(
    trimmed: &JsString,
    preferences: &mut Object,
) -> Result<(), JsError> {
    if let Some(verbosity) = detect_verbosity_preference(trimmed)? {
        set(preferences, "verbosity", verbosity);
    }
    if let Some(style) = detect_communication_style_preference(trimmed)? {
        set(preferences, "communicationStyle", style);
    }

    let format = detect_response_format_preference(trimmed)?;
    if let Some(name) = format.format {
        set(preferences, "responseFormat", name);
    }
    let instruction = format.instruction.filter(|i| !i.is_empty());
    let given = instruction.is_some();
    if let Some(instruction) = instruction {
        set(preferences, "responseFormatInstruction", instruction);
    }

    if has(ULTRATHINK_DISABLE, trimmed)? {
        preferences.insert("ultrathinkMode", Value::Bool(false));
    } else if has(ULTRATHINK_ENABLE, trimmed)? {
        preferences.insert("ultrathinkMode", Value::Bool(true));
    }

    let from_now_on = js::group1(
        &js::re(
            r"(?:bundan\s+sonra|from\s+now\s+on|her\s+zaman|always)\s+(.+)$",
            "iu",
        )?,
        trimmed,
    )?;
    let Some(tail) = from_now_on else {
        return Ok(());
    };
    let tail = sanitize_preference_text(&first_sentence(&tail)?, 220)?;
    if !given
        && !tail.is_empty()
        && has(
            r"\b(cevap|yanıt|reply|respond|format|style|üslup|uslup|ton|tone|json|bullet|madde|tablo|table)\b",
            &tail,
        )?
    {
        set(preferences, "responseFormatInstruction", tail);
    }
    Ok(())
}
