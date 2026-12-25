//! `learning/feedback/correction-detector.ts`: a user correcting the agent in natural language.

use std::cell::RefCell;

use sb_js::JsString;
use sb_js::json::Value;

use super::turkish_letters::fold_turkish_letters;
use crate::text::is;

/// One turn of the conversation, as the session stores it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentTurn {
    pub role: String,
    pub content: Value,
}

// English, then Turkish. The Turkish ones are spelled without Turkish letters: they run on the
// folded text.
const PATTERNS: [&str; 11] = [
    r"^no[,\s]",
    r"\bwrong\b",
    r"\binstead\b",
    r"\bincorrect\b",
    r"\bactually[,\s]",
    r"\bnot like that\b",
    r"\bthat's not right\b",
    r"\bdon'?t do that\b",
    r"\bhayir\b",
    r"\byanlis\b",
    r"\bdogru degil\b",
];

thread_local! {
    static COMPILED: RefCell<Vec<sb_js::Regex>> = RefCell::new(
        PATTERNS
            .iter()
            // The patterns are literals.
            .filter_map(|p| sb_js::Regex::new(p, "i").ok())
            .collect(),
    );
}

/// The longest message still read as a correction, in UTF-16 units.
pub const MAX_CORRECTION_CHARS: usize = 280;

/// The text of one message, joining the text blocks of a structured one.
fn turn_text(content: &Value) -> JsString {
    let trimmed = |s: &JsString| JsString::from_units(sb_js::trim_units(s.units()).to_vec());
    match content {
        Value::String(s) => trimmed(s),
        Value::Array(blocks) => {
            let mut joined: Vec<u16> = Vec::new();
            let mut any = false;
            for block in blocks {
                let Some(record) = block.as_object() else {
                    continue;
                };
                let is_text = record
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| is(t, "text"));
                let Some(text) = record.get("text").and_then(Value::as_str) else {
                    continue;
                };
                if !is_text || text.is_empty() {
                    continue;
                }
                if any {
                    joined.push(u16::from(b' '));
                }
                any = true;
                joined.extend_from_slice(text.units());
            }
            JsString::from_units(sb_js::trim_units(&joined).to_vec())
        }
        _ => JsString::new(),
    }
}

/// `CorrectionDetector`.
pub struct CorrectionDetector;

impl CorrectionDetector {
    /// Short enough to be a reply to the agent, and holding a contradiction.
    pub fn is_correction(text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        if sb_js::len16(sb_js::trim(text)) > MAX_CORRECTION_CHARS {
            return false;
        }
        let folded = fold_turkish_letters(text);
        COMPILED.with_borrow_mut(|patterns| {
            patterns
                .iter_mut()
                .any(|p| p.test(&folded).unwrap_or(false))
        })
    }

    /// The text of the most recent assistant message, or `None` when there is none or its last
    /// turn was tool calls only.
    pub fn last_agent_text(messages: &[AgentTurn]) -> Option<JsString> {
        let message = messages.iter().rev().find(|m| m.role == "assistant")?;
        let text = turn_text(&message.content);
        (!text.is_empty()).then_some(text)
    }
}
