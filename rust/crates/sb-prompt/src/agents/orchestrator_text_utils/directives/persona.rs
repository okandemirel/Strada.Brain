//! The assistant persona a message asks for.

use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString};

use super::autonomy::{self, SENTENCE_MAX_CHARS};
use super::{build_directive_segments, sanitize_preference_text, trim_directive_tail};
use crate::js;

const PERSONA_PATTERNS: [&str; 3] = [
    r"(?:sen(?:in)?|assistant|strada(?:['’]n[ıiuü]n)?|your)\s+(?:persona(?:['’][a-zçğıöşü]+)?\b|role\b|rol(?:['’][a-zçğıöşü]+)?\b|kimli(?:ğ|g)(?:in|i)?)\s*(?:should\s+be|be|olsun|ol(?:acak|sun)?|:|-)?\s*(.+)$",
    r"(?:persona(?:['’][a-zçğıöşü]+)?\b|role\b|rol(?:['’][a-zçğıöşü]+)?\b|kimli(?:ğ|g)(?:in|i)?)\s*(?:should\s+be|be|olsun|ol(?:acak|sun)?|:|-)?\s*(.+)$",
    r"(?:bundan\s+sonra|from\s+now\s+on)\s+(?:bir\s+|a\s+|an\s+)?(.+?)\s+(?:gibi\s+(?:davran|ol)|act\s+like)\b",
];
const PERSONALITY_PATTERNS: [&str; 2] = [
    r"(?:sen(?:in)?|assistant|strada(?:['’]n[ıiuü]n)?|your)\s+(?:personality(?:['’][a-zçğıöşü]+)?\b|kişili(?:ğ|g)(?:in|i)?|character(?:['’][a-zçğıöşü]+)?\b|vibe\b|tone\b|üslup\b|uslup\b)\s*(?:should\s+be|be|olsun|ol(?:acak|sun)?|:|-)?\s*(.+)$",
    r"(?:personality(?:['’][a-zçğıöşü]+)?\b|kişili(?:ğ|g)(?:in|i)?|character(?:['’][a-zçğıöşü]+)?\b|vibe\b|tone\b|üslup\b|uslup\b)\s*(?:should\s+be|be|olsun|ol(?:acak|sun)?|:|-)?\s*(.+)$",
];

fn extract_directive_preference(
    text: &JsString,
    patterns: &[&'static str],
    max_length: i64,
) -> Result<Option<JsString>, JsError> {
    for segment in build_directive_segments(text)? {
        for &pattern in patterns {
            let Some(captured) = js::group1(&js::re(pattern, "iu")?, &segment)? else {
                continue;
            };
            let trimmed = sanitize_preference_text(&trim_directive_tail(&captured)?, max_length)?;
            if !trimmed.is_empty() {
                return Ok(Some(trimmed));
            }
        }
    }
    Ok(None)
}

pub fn detect_assistant_persona_preference(text: &JsString) -> Result<Option<JsString>, JsError> {
    let builtin = js::re(
        "^(?:formal|casual|minimal|default|brief|detailed|moderate|use|kullan|switch|activate|set|geç|gec|dön|don)$",
        "iu",
    )?;
    for segment in build_directive_segments(text)? {
        let Some(candidate) = extract_directive_preference(&segment, &PERSONA_PATTERNS, 120)?
        else {
            continue;
        };
        if !js::test(&builtin, &candidate)? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

pub fn detect_assistant_personality_preference(
    text: &JsString,
) -> Result<Option<JsString>, JsError> {
    for segment in build_directive_segments(text)? {
        if let Some(candidate) = extract_directive_preference(&segment, &PERSONALITY_PATTERNS, 180)?
        {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

// A persona switch is refused to a guest, so like an autonomy directive it must be a whole
// sentence: a switch verb and the persona.
const NOUN: &str = r"(?:persona|personality|profile)";
const ARTICLE: &str = r"(?:(?:the|your|my|a)\s+)?";
const TR_VERB: &str = r"(?:geri\s+)?(?:kullan(?:[ıi]n|al[ıi]m)?|ge[çc](?:in|elim)?|se[çc](?:in)?|d[öo]n(?:[üu]n|elim)?|aktif\s+et(?:in)?|etkinle[şs]tir(?:in)?)";

fn switch_sentence_re(persona: &JsString) -> Result<RegExp, JsError> {
    // The persona is ASCII letters, digits, `_` and `-`, none of which needs escaping.
    let name = persona.to_string_lossy();
    let directive = [
        // "Switch to casual mode", "Go back to default"
        format!(r"(?:switch|change|go|revert|return)\s+(?:back\s+)?to\s+{ARTICLE}{name}(?:\s+(?:{NOUN}|mode))?"),
        // "Use the formal persona"
        format!(r"(?:use|activate|enable|select|choose|pick|apply|load|adopt)\s+{ARTICLE}{name}\s+{NOUN}"),
        // "Set your persona to minimal"
        format!(r"(?:set|change|switch)\s+{ARTICLE}{NOUN}\s+to\s+{ARTICLE}{name}"),
        // "Formal persona kullan", "Casual moda geç"
        [&name, r"\s+(?:persona|profil|mod)[\p{L}'’]*\s+", TR_VERB].concat(),
    ]
    .join("|");
    autonomy::sentence_re(&directive)
}

/// The available persona a message asks to switch to.
pub fn detect_active_persona_preference(
    text: &JsString,
    available: &[JsString],
) -> Result<Option<JsString>, JsError> {
    let valid = js::re("^[a-z0-9_-]{1,40}$", "i")?;
    let mut personas: Vec<JsString> = Vec::new();
    for persona in available {
        let persona = js::trim(persona);
        if js::test(&valid, &persona)? && !personas.contains(&persona) {
            personas.push(persona);
        }
    }
    if personas.is_empty() {
        return Ok(None);
    }

    let normalized = autonomy::normalized(text)?;
    let lowered = js::lower(&normalized);
    let mut sentences = Vec::new();
    for sentence in autonomy::sentences(&normalized)? {
        if sentence.len() <= SENTENCE_MAX_CHARS {
            sentences.push(autonomy::bare(&sentence)?);
        }
    }
    personas.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for persona in personas {
        if lowered.index_of(&js::lower(&persona), 0).is_none() {
            continue;
        }
        let directive = switch_sentence_re(&persona)?;
        for sentence in &sentences {
            if js::test(&directive, sentence)? {
                return Ok(Some(persona));
            }
        }
    }
    Ok(None)
}
