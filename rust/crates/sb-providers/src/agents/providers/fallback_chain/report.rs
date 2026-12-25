//! What the chain says when it has nothing left to ask.

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_js::number::{number_to_string, round};
use sb_js::{JsString, trim_units};

use super::Inner;
use super::classify::sanitized;
use crate::agents::providers::js_value::{is_nullish, prop, to_number};
use crate::re::{fixed, test};

fixed!(SPACE, r"\s", "u");

/// A wait a person can act on: seconds under a minute, then minutes, then hours.
fn format_wait_ms(ms: f64) -> String {
    if ms < 60_000.0 {
        return format!("{}s", number_to_string(round(ms / 1000.0).max(1.0)));
    }
    let minutes = round(ms / 60_000.0);
    if minutes < 60.0 {
        return format!("{}m", number_to_string(minutes));
    }
    let hours = (minutes / 60.0).floor();
    format!(
        "{}h {}m",
        number_to_string(hours),
        number_to_string(minutes % 60.0)
    )
}

/// `text.replace(/\s+/gu, " ")`.
fn collapse_spaces(text: &JsString) -> Result<JsString, AppError> {
    let mut out = Vec::with_capacity(text.len());
    let mut spacing = false;
    for &unit in text.units() {
        // Every `\s` character is a single code unit.
        let space = match char::from_u32(u32::from(unit)) {
            Some(c) => test(&SPACE, c.encode_utf8(&mut [0; 4])).map_err(super::classify::threw)?,
            None => false,
        };
        if !space {
            out.push(unit);
        } else if !spacing {
            out.push(u16::from(b' '));
        }
        spacing = space;
    }
    Ok(JsString::from_units(out))
}

/// `(entry?.lastError ?? "").trim()`.
fn last_error_of(entry: Option<&Value>) -> Result<JsString, AppError> {
    let value = prop(entry, "lastError");
    if is_nullish(&value) {
        return Ok(JsString::from(""));
    }
    match &value {
        Value::String(text) => Ok(JsString::from_units(trim_units(text.units()).to_vec())),
        _ => Err(AppError {
            name: "TypeError".to_owned(),
            ..AppError::new("((intermediate value) ?? \"\").trim is not a function")
        }),
    }
}

/// Who is cooling, why, and when the chain has capacity again. `names`: one per member.
pub fn describe_cooling_chain(
    names: &[String],
    entry_of: impl Fn(&str) -> Option<Value>,
    now: f64,
) -> Result<String, AppError> {
    let mut seats: Vec<&String> = Vec::new();
    for name in names {
        if !seats.contains(&name) {
            seats.push(name);
        }
    }
    let mut parts = Vec::new();
    let mut soonest = f64::INFINITY;
    for name in seats {
        let entry = entry_of(name);
        let until = prop(entry.as_ref(), "cooldownUntil");
        let until = if is_nullish(&until) {
            0.0
        } else {
            to_number(&until)
        };
        let left_ms = until - now;
        if left_ms > 0.0 && left_ms < soonest {
            soonest = left_ms;
        }
        let said = last_error_of(entry.as_ref())?;
        let cause = sanitized(&said.to_string_lossy())?;
        let cause = collapse_spaces(&cause)?.slice(0, Some(120));
        let wait = if left_ms > 0.0 {
            format!("{} left", format_wait_ms(left_ms))
        } else {
            "no cooldown recorded".to_owned()
        };
        let cause = if cause.is_empty() {
            String::new()
        } else {
            format!(" ({})", cause.to_string_lossy())
        };
        parts.push(format!("{name}: {wait}{cause}"));
    }
    if parts.is_empty() {
        return Ok("The chain has no members.".to_owned());
    }
    let head = if soonest.is_finite() {
        format!("Soonest capacity in {}. ", format_wait_ms(soonest))
    } else {
        String::new()
    };
    Ok(format!("{head}{}", parts.join("; ")))
}

impl Inner {
    /// The terminal reason names what this call measured.
    pub(super) fn terminal_error(
        &self,
        attempted: usize,
        probe_failed: usize,
        last_error: Option<&AppError>,
    ) -> Result<AppError, AppError> {
        let said = || sanitized(last_error.map_or("", |e| e.message.as_str()));
        let detail = if attempted > 0 {
            format!("Last error: {}", said()?.to_string_lossy())
        } else if probe_failed > 0 {
            let cooled = self.seat_count() as f64 - probe_failed as f64;
            let cooled = if cooled > 0.0 {
                format!(", {} still in cooldown", number_to_string(cooled))
            } else {
                String::new()
            };
            format!(
                "{probe_failed} provider(s) failed the recovery probe{cooled}. Last probe error: {}",
                said()?.to_string_lossy()
            )
        } else {
            // The registry holds each member's cause and expiry; say them. The leading
            // sentence is kept verbatim: callers match on it.
            format!(
                "All providers are in cooldown. {}",
                describe_cooling_chain(
                    &self.names(),
                    |name| self.health.get_entry(name).map(|entry| entry.0),
                    sb_rt::date_now(),
                )?
            )
        };
        Ok(AppError::new(format!(
            "All providers failed or unavailable. {detail}"
        )))
    }
}
