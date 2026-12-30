//! The visible answer: read back from the transcript, else the stop's own words.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_js::JsString;
use sb_js::json::Value;
use sb_session::agents::message::{content, interpolated, is, property, role_is};
use sb_values::agents::resilience_messages::get_resilience_message;

use super::port::EnginePort;
use crate::agent_core::runner::orchestrator_port::SynthesizedFinal;

/// A string, or the `text` blocks of a list joined; a final answer leaks no other block.
fn extract_assistant_text(content: &Value) -> Result<JsString, sb_js::JsError> {
    if let Some(text) = content.as_str() {
        return Ok(text.clone());
    }
    let mut out = JsString::new();
    let Some(blocks) = content.as_array() else {
        return Ok(out);
    };
    // Reading `type` of a nullish block throws.
    if let Some(block) = blocks
        .iter()
        .find(|b| matches!(b, Value::Null | Value::Undefined))
    {
        return Err(sb_js::JsError {
            kind: sb_js::ErrorKind::TypeError,
            message: format!(
                "Cannot read properties of {} (reading 'type')",
                if matches!(block, Value::Null) {
                    "null"
                } else {
                    "undefined"
                }
            ),
        });
    }
    for (i, block) in blocks.iter().filter(|b| is(b, "type", "text")).enumerate() {
        if i > 0 {
            out.push_str("\n");
        }
        // `join` writes a nullish member as nothing.
        let text = property(block, "text");
        if !matches!(text, Value::Null | Value::Undefined) {
            out.push(&interpolated(text)?);
        }
    }
    Ok(out)
}

fn said(text: JsString) -> SynthesizedFinal {
    SynthesizedFinal {
        summary: text.clone(),
        text,
    }
}

impl EnginePort {
    pub(super) fn read_final(
        &self,
        reason: Option<&str>,
        status: TerminalStatus,
    ) -> Result<SynthesizedFinal, AppError> {
        let c = self.ctx()?;
        let transcript = Rc::clone(&self.deps.session_manager()).get_visible_transcript(&c.session);
        let last = transcript.iter().rev().find(|m| role_is(m, "assistant"));
        let visible = match last {
            Some(m) => extract_assistant_text(content(m)).map_err(crate::error::js_error)?,
            None => JsString::new(),
        };
        let read_back = JsString::from_units(sb_js::trim_units(visible.units()).to_vec());
        if !read_back.is_empty() {
            return Ok(said(read_back));
        }
        // Nothing visible: a stop says why, so it does not read as a success.
        if let Some(key) = self.deps.map_terminal_reason_to_message_key(reason, status) {
            let language = c
                .profile_language
                .clone()
                .unwrap_or_else(|| self.deps.default_language());
            let text =
                get_resilience_message(key, &language, None).map_err(crate::error::js_error)?;
            return Ok(said(text));
        }
        Ok(said("Task completed.".into()))
    }
}
