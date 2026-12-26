//! The session file: what is written of a session and how it is read back.

use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::{JsString, date};
use sb_rt::date_now;

use crate::SessionError;
use crate::agents::conversation_normalizer::normalize_conversation;
use crate::agents::log::{self, field};
use crate::agents::message::{Message, interpolated, nullish, spread, type_error};
use crate::agents::session_compaction::{MAX_ROLLING_SUMMARY_CHARS, cap_rolling_summary};

use super::{Session, SessionManager};

const MAX_PERSISTED_MESSAGES: usize = 50;
const SESSION_EXPIRY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// The most consumed write rejections kept.
pub(super) const MAX_CONSUMED_WRITE_REJECTIONS: usize = 32;

/// `new Date(value).getTime()`.
fn date_of(value: &Value) -> f64 {
    match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => date::time_clip(f64::from(u8::from(*b))),
        Value::Number(n) => date::time_clip(*n),
        Value::String(s) => date::parse(&s.to_string_lossy()),
        other => interpolated(other).map_or(f64::NAN, |s| date::parse(&s.to_string_lossy())),
    }
}

/// A message a session file may bring back: a user or assistant turn with a text, `null` or list
/// content. Of a list only the blocks with a string `type` stay.
fn valid_message(value: &Value) -> Option<Message> {
    let message = value.as_object()?;
    let role = message.get("role")?.as_str()?;
    if role != "user" && role != "assistant" {
        return None;
    }
    Some(match message.get("content")? {
        Value::String(_) | Value::Null => Rc::new(message.clone()),
        Value::Array(blocks) => {
            let typed = blocks
                .iter()
                .filter(|b| b.get("type").is_some_and(|t| t.as_str().is_some()))
                .cloned()
                .collect();
            Rc::new(spread(message, "content", Value::Array(typed)))
        }
        _ => return None,
    })
}

fn read(json: &str) -> Option<Session> {
    let data = sb_js::json::parse(json).ok()?;
    if nullish(&data) {
        return None;
    }
    let member = |key: &str| data.get(key).cloned().unwrap_or(Value::Undefined);
    let last_activity = date_of(&member("lastActivity"));
    if date_now() - last_activity > SESSION_EXPIRY_MS {
        return None; // expired
    }
    // A tampered file must not bring in other shapes.
    let valid: Vec<Message> = data
        .get("messages")
        .and_then(Value::as_array)
        .map(|messages| messages.iter().filter_map(valid_message).collect())
        .unwrap_or_default();
    // Files written before the persisted slice was repaired can still open mid-exchange.
    let messages = normalize_conversation(&valid).ok()?.unwrap_or(valid);
    let reflection_override_count = member("reflectionOverrideCount")
        .as_number()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .unwrap_or(0.0);
    // An over-long summary is cut, not discarded.
    let compaction_summary = member("compactionSummary")
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|raw| {
            let capped = cap_rolling_summary(raw);
            if capped.len() < raw.len() {
                // There may be no logger.
                let _ = log::debug(
                    "Restored compaction summary truncated to rolling cap",
                    [
                        field("original", Value::Number(raw.len() as f64)),
                        field("capped", Value::Number(MAX_ROLLING_SUMMARY_CHARS as f64)),
                    ],
                );
            }
            capped
        });
    let consumed_write_rejections = member("consumedWriteRejections").as_array().map(|held| {
        let strings: Vec<JsString> = held.iter().filter_map(|v| v.as_str().cloned()).collect();
        let from = strings.len().saturating_sub(MAX_CONSUMED_WRITE_REJECTIONS);
        strings.into_iter().skip(from).collect()
    });
    let held = |key: &str| Some(member(key)).filter(|v| !matches!(v, Value::Undefined));
    Some(Session {
        messages,
        visible_messages: Some(Vec::new()),
        last_activity,
        conversation_scope: held("conversationScope"),
        profile_key: held("profileKey"),
        last_journal_snapshot: held("lastJournalSnapshot"),
        reflection_override_count: Some(reflection_override_count),
        compaction_summary,
        consumed_write_rejections,
        ..Session::default()
    })
}

impl SessionManager {
    /// The session file's text. It holds the last 50 messages, repaired: the cap cuts wherever it
    /// lands, usually through a tool exchange.
    pub fn serialize_session(session: &Session) -> Result<String, SessionError> {
        let from = session
            .messages
            .len()
            .saturating_sub(MAX_PERSISTED_MESSAGES);
        let tail = session.messages.get(from..).unwrap_or_default();
        let repaired = super::js(normalize_conversation(tail))?;
        let messages = repaired
            .as_deref()
            .unwrap_or(tail)
            .iter()
            .map(|m| Value::Object((**m).clone()))
            .collect();
        let last_activity = date::to_iso_string(session.last_activity).ok_or_else(|| {
            let mut error = type_error("Invalid time value");
            error.kind = sb_js::ErrorKind::RangeError;
            SessionError::from(error)
        })?;

        let mut data = Object::new();
        data.insert("messages", Value::Array(messages));
        data.insert("lastActivity", Value::String(last_activity.into()));
        let mut held = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                data.insert(key, value);
            }
        };
        held("conversationScope", session.conversation_scope.clone());
        held("profileKey", session.profile_key.clone());
        held("lastJournalSnapshot", session.last_journal_snapshot.clone());
        held(
            "reflectionOverrideCount",
            session.reflection_override_count.map(Value::Number),
        );
        held(
            "compactionSummary",
            session.compaction_summary.clone().map(Value::String),
        );
        held(
            "consumedWriteRejections",
            session
                .consumed_write_rejections
                .as_ref()
                .map(|held| Value::Array(held.iter().cloned().map(Value::String).collect())),
        );
        super::js(sb_js::json::stringify(&Value::Object(data)))
    }

    /// The session a file holds; `None` when it is expired or cannot be read.
    pub fn deserialize_session(json: &str) -> Option<Session> {
        read(json)
    }
}
