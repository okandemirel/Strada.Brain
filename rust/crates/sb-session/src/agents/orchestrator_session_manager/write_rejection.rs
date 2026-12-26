//! The visible text of a parked plan review and of a refused self-managed write.

use std::cell::RefCell;

use sb_js::json::Value;
use sb_js::{JsError, JsString, Regex};
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};

use crate::SessionError;
use crate::agents::message::{content, interpolated, is, property, role_is};

use super::codec::MAX_CONSUMED_WRITE_REJECTIONS;
use super::shell_write_inference::{default_is_write_capable, write_succeeded_after};
use super::{SessionManager, SessionRef, format_plan_review_message};

thread_local! {
    /// A bare ack that produced no safer replacement.
    static LOW_SIGNAL_ACK: RefCell<Regex> = RefCell::new(
        Regex::new(
            r"^(?:adjusted|done|ok(?:ay)?|noted|ack(?:nowledged)?|revised|updated|handled|understood|fixed)\.?$",
            "iu",
        )
        .expect("the original's pattern"),
    );
    static REJECTION: RefCell<Regex> = RefCell::new(
        Regex::new(r"for '([^']+)':\s*(.+?)\.\s*Choose a safer bounded operation", "iu")
            .expect("the original's pattern"),
    );
}

const REJECTED: &str = "Self-managed write review rejected";

fn starts_with(text: &JsString, prefix: &str) -> bool {
    text.units().starts_with(JsString::from(prefix).units())
}

/// The tool and the reason the rejection names.
fn named(block: &JsString) -> Result<(JsString, JsString), JsError> {
    let found = REJECTION.with_borrow_mut(|re| {
        re.set_last_index(0);
        re.engine().try_exec(block.units())
    })?;
    let group = |i| {
        found
            .as_ref()
            .and_then(|m| m.group(block.units(), i))
            .map(<[u16]>::to_vec)
    };
    let tool = group(1).map_or_else(|| "write-capable action".into(), JsString::from_units);
    let reason = match group(2) {
        Some(reason) => JsString::from_units(sb_js::trim_units(&reason).to_vec()),
        None => JsString::from_units(sb_js::trim_units(block.units()).to_vec()),
    };
    Ok((tool, reason))
}

impl SessionManager {
    /// When the end-turn draft is a bare ack and the session holds a refused write that no later
    /// write replaced, the text that says why execution stopped. Each refusal is told once.
    ///
    /// `is_write_capable` says which tools can write; `None` goes by the name.
    pub fn get_pending_self_managed_write_rejection_visible_text(
        &self,
        session: &SessionRef,
        draft: Option<&JsString>,
        is_write_capable: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<Option<JsString>, SessionError> {
        let stripped = strip_internal_decision_markers(Some(draft.unwrap_or(&JsString::new())));
        let normalized = JsString::from_units(sb_js::trim_units(stripped.units()).to_vec());
        // An empty draft is not an acknowledgement.
        let ack = !normalized.is_empty()
            && LOW_SIGNAL_ACK.with_borrow_mut(|re| {
                re.set_last_index(0);
                re.test_js(&normalized)
            })?;
        if !ack {
            return Ok(None);
        }
        let is_write_capable = is_write_capable.unwrap_or(&default_is_write_capable);

        let messages = session.borrow().messages.clone();
        for (index, message) in messages.iter().enumerate().rev() {
            let Value::Array(blocks) = content(message) else {
                continue;
            };
            if !role_is(message, "user") {
                continue;
            }
            for (block_index, block) in blocks.iter().enumerate().rev() {
                if !is(block, "type", "tool_result") {
                    continue;
                }
                let Some(text) = property(block, "content").as_str() else {
                    continue;
                };
                if !starts_with(text, REJECTED) {
                    continue;
                }
                // Resolved by a later successful write.
                if write_succeeded_after(&messages, index, block_index, is_write_capable)? {
                    continue;
                }

                // Each refusal stops the run once, remembered per session and per call.
                let mut fingerprint = interpolated(property(block, "tool_use_id"))?;
                fingerprint.push_str("|");
                fingerprint.push(&text.slice(0, Some(120)));
                {
                    let session = &mut *session.borrow_mut();
                    let consumed = session.consumed_write_rejections.get_or_insert_default();
                    if consumed.contains(&fingerprint) {
                        continue;
                    }
                    consumed.push(fingerprint);
                    let over = consumed.len().saturating_sub(MAX_CONSUMED_WRITE_REJECTIONS);
                    consumed.drain(..over);
                }

                let (tool, reason) = named(text)?;
                let mut out = JsString::from("Execution stopped because the proposed '");
                out.push(&tool);
                out.push_str("' operation was rejected by autonomous safety review.\n\nReason: ");
                out.push(&reason);
                out.push_str(".\n\nThe reason above is the guidance you have. Propose a narrower command that does only what the task needs, or use a dedicated tool instead of the shell.");
                return Ok(Some(out));
            }
        }
        Ok(None)
    }

    pub fn get_pending_plan_review_visible_text(&self, chat_id: &str) -> Option<JsString> {
        let gate = self.deps.interaction_policy.get(chat_id)?;
        if gate.kind != "plan-review-required" {
            return None;
        }
        if let Some(plan) = gate
            .plan_text
            .filter(|p| !sb_js::trim_units(p.units()).is_empty())
        {
            return Some(format_plan_review_message(&plan));
        }
        Some(
            "Plan review requested before execution.\n\nA concrete plan still needs to be shown before write-capable execution continues.\n\nReply with your approval or requested changes before write-capable execution continues."
                .into(),
        )
    }

    pub fn format_boundary_visible_text(
        &self,
        decision: &InteractionBoundaryDecision,
    ) -> Option<JsString> {
        let text = decision.visible_text.as_ref().filter(|t| !t.is_empty())?;
        Some(
            if decision.kind == InteractionBoundaryDecisionKind::PlanReview {
                format_plan_review_message(text)
            } else {
                text.clone()
            },
        )
    }
}
