//! The writer's reply.

use std::collections::HashSet;

use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};
use sb_values::agents::leaked_reasoning::strip_leaked_reasoning;

use super::writer_prompt::{glue, join};
use crate::campaign::scope_types::{AcceptanceCheckBody, AcceptanceUnbound};

const REPLY_KEYS: [&str; 2] = ["checks", "unbound"];
const CHECK_KEYS: [&str; 5] = ["rid", "setup", "act", "observe", "body"];
const UNBOUND_KEYS: [&str; 2] = ["rid", "missingObservable"];

/// What [`parse_writer_reply`] makes of a reply.
#[derive(Clone, Debug, PartialEq)]
pub enum WriterReply {
    Read {
        checks: Vec<AcceptanceCheckBody>,
        unbound: Vec<AcceptanceUnbound>,
    },
    /// Why the reply is refused.
    Refused(JsString),
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `JSON.stringify(value)` in a template.
fn stringified(value: Option<&Value>) -> Result<JsString, JsError> {
    Ok(match value {
        Some(value) => json::stringify(value)?.as_str().into(),
        None => "undefined".into(),
    })
}

/// The keys of `object` that the contract does not name, quoted and joined.
fn unknown_keys(object: &Object, known: &[&str]) -> Result<Option<JsString>, JsError> {
    let mut quoted = Vec::new();
    for (key, _) in object.iter() {
        if !known.iter().any(|k| *key == **k) {
            quoted.push(stringified(Some(&Value::String(key.clone())))?);
        }
    }
    Ok((!quoted.is_empty()).then(|| join(quoted.iter().map(JsString::units), ", ")))
}

/// The rows asked and those answered so far.
struct Claims<'a> {
    wanted: &'a [String],
    answered: HashSet<String>,
}

impl Claims<'_> {
    fn claim(
        &mut self,
        rid: Option<&Value>,
        place: &str,
    ) -> Result<Result<String, JsString>, JsError> {
        let asked = rid
            .and_then(Value::as_str)
            .and_then(|rid| self.wanted.iter().find(|w| *rid == *w.as_str()));
        let Some(rid) = asked else {
            return Ok(Err(glue(&[
                &units(&format!("{place}.rid ")),
                stringified(rid)?.units(),
                &units(" is not one of the rows asked"),
            ])));
        };
        if !self.answered.insert(rid.clone()) {
            return Ok(Err(format!("row {rid} is answered more than once")
                .as_str()
                .into()));
        }
        Ok(Ok(rid.clone()))
    }
}

fn refused(why: impl Into<JsString>) -> Result<WriterReply, JsError> {
    Ok(WriterReply::Refused(why.into()))
}

/// The writer's reply, or why it is refused. Strict: one JSON object, alone or as the only thing
/// in one ```json fence, with exactly the contract's keys, every rid one that was asked, each row
/// answered once. A reply that breaks the contract anywhere is refused whole. A null part is an
/// absent part.
pub fn parse_writer_reply(text: &JsString, asked: &[String]) -> Result<WriterReply, JsError> {
    let stripped = strip_leaked_reasoning(Some(text));
    let answer = stripped.text;
    if stripped.reasoning_only {
        return refused("the reply is reasoning that never closed, with no answer after it");
    }
    if answer.is_empty() {
        return refused("the reply is empty");
    }
    let fenced =
        re!(r"^```(?:json)?[ \t]*\r?\n([\s\S]*?)\r?\n?```$", "i").exec_u(answer.units())?;
    let document = match &fenced {
        Some(found) => {
            JsString::from_units(found.group(answer.units(), 1).unwrap_or_default().to_vec())
        }
        None => answer.clone(),
    };
    let value = match json::parse_js_worded(&document) {
        Ok(value) => value,
        Err(message) => {
            return refused(glue(&[
                &units("it is not JSON ("),
                message.units(),
                &units(")"),
            ]));
        }
    };
    let Some(value) = value.as_object() else {
        return refused("it is not a JSON object");
    };
    if let Some(extra) = unknown_keys(value, &REPLY_KEYS)? {
        return refused(glue(&[
            &units("it has unknown key(s) "),
            extra.units(),
            &units("; the object has only \"checks\" and \"unbound\""),
        ]));
    }
    let list = |key: &str| match value.get(key) {
        None | Some(Value::Null) => Some(&[][..]),
        Some(found) => found.as_array(),
    };
    let checks_raw = list("checks");
    let unbound_raw = list("unbound");
    let Some(checks_raw) = checks_raw else {
        return refused("\"checks\" is not an array");
    };
    let Some(unbound_raw) = unbound_raw else {
        return refused("\"unbound\" is not an array");
    };

    let mut claims = Claims {
        wanted: asked,
        answered: HashSet::new(),
    };

    let mut checks = Vec::new();
    for (i, raw) in checks_raw.iter().enumerate() {
        let place = format!("checks[{i}]");
        let Some(raw) = raw.as_object() else {
            return refused(format!("{place} is not an object").as_str());
        };
        if let Some(unknown) = unknown_keys(raw, &CHECK_KEYS)? {
            return refused(glue(&[
                &units(&format!("{place} has unknown key(s) ")),
                unknown.units(),
                &units("; a check has only rid, setup, act, observe and body"),
            ]));
        }
        let rid = match claims.claim(raw.get("rid"), &place)? {
            Ok(rid) => rid,
            Err(why) => return refused(why),
        };
        let mut check = AcceptanceCheckBody {
            rid,
            ..AcceptanceCheckBody::default()
        };
        for (part, slot) in [
            ("setup", &mut check.setup),
            ("act", &mut check.act),
            ("observe", &mut check.observe),
            ("body", &mut check.body),
        ] {
            match raw.get(part) {
                None | Some(Value::Null) => {}
                Some(Value::String(text)) => *slot = Some(text.clone()),
                Some(_) => {
                    return refused(format!("{place}.{part} is not a string of C#").as_str());
                }
            }
        }
        checks.push(check);
    }

    let mut unbound = Vec::new();
    for (i, raw) in unbound_raw.iter().enumerate() {
        let place = format!("unbound[{i}]");
        let Some(raw) = raw.as_object() else {
            return refused(format!("{place} is not an object").as_str());
        };
        if let Some(unknown) = unknown_keys(raw, &UNBOUND_KEYS)? {
            return refused(glue(&[
                &units(&format!("{place} has unknown key(s) ")),
                unknown.units(),
                &units("; an unbound row has only rid and missingObservable"),
            ]));
        }
        let rid = match claims.claim(raw.get("rid"), &place)? {
            Ok(rid) => rid,
            Err(why) => return refused(why),
        };
        let missing = raw
            .get("missingObservable")
            .and_then(Value::as_str)
            .map(|m| sb_js::trim_units(m.units()))
            .filter(|m| !m.is_empty());
        let Some(missing) = missing else {
            return refused(
                format!(
                    "{place}.missingObservable does not say what the game would have to expose"
                )
                .as_str(),
            );
        };
        unbound.push(AcceptanceUnbound {
            rid,
            missing_observable: JsString::from_units(missing.to_vec()),
        });
    }
    Ok(WriterReply::Read { checks, unbound })
}

/// The check as the writer returned it, for a regeneration prompt.
pub(super) fn check_text(check: &AcceptanceCheckBody) -> Result<JsString, JsError> {
    let mut parts = Object::new();
    for (part, value) in [
        ("setup", &check.setup),
        ("act", &check.act),
        ("observe", &check.observe),
        ("body", &check.body),
    ] {
        if let Some(value) = value {
            parts.insert(part, Value::String(value.clone()));
        }
    }
    Ok(json::stringify_pretty(&Value::Object(parts), "  ")?
        .as_str()
        .into())
}
