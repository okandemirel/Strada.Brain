//! `agents/autonomy/interaction-policy.ts`: the write gate a plan review parks.

use std::collections::HashMap;

use sb_js::unicode::{Form, normalize_js};
use sb_js::{JsError, JsString};

use super::review_text::{lower, trim};

/// `InteractionGateKind`: the one value there is.
pub const PLAN_REVIEW_REQUIRED: &str = "plan-review-required";

#[derive(Clone, Debug, PartialEq)]
pub struct InteractionGateState {
    pub kind: &'static str,
    pub reason: JsString,
    pub requested_at: f64,
    pub blocks_write: bool,
    pub plan_text: Option<JsString>,
    /// Identity key of the user who asked for the plan.
    pub requested_by: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InteractionWriteBlock {
    pub kind: &'static str,
    pub reason: JsString,
}

const PLAN_APPROVAL_WORDS: &[&str] = &[
    "approve",
    "approved",
    "proceed",
    "continue",
    "yes",
    "ok",
    "okay",
    "lgtm",
    "tamam",
    "devam",
    "uygun",
    "evet",
    "onay",
    "onayla",
    "onaylıyorum",
    "onaylandı",
];
const PLAN_APPROVAL_PHRASES: &[(&str, &str)] = &[
    ("go", "ahead"),
    ("looks", "good"),
    ("sounds", "good"),
    ("ship", "it"),
];
/// Words that may accompany an approval without changing what it means.
const PLAN_APPROVAL_FILLER: &[&str] = &[
    "go",
    "ahead",
    "looks",
    "sounds",
    "good",
    "great",
    "fine",
    "perfect",
    "ship",
    "it",
    "please",
    "thanks",
    "thank",
    "you",
    "sure",
    "yep",
    "yeah",
    "alright",
    "the",
    "plan",
    "with",
    "that",
    "this",
    "lets",
    "let's",
    "let’s",
    "do",
    "all",
    "right",
    "lütfen",
    "teşekkürler",
    "sağol",
    "et",
    "edelim",
    "edebilirsin",
    "olur",
    "hadi",
    "başla",
];
const PLAN_APPROVAL_MAX_WORDS: usize = 8;

fn is_plan_approval_message(text: &JsString) -> Result<bool, JsError> {
    let normalized = lower(&trim(&normalize_js(text, Form::Nfc))).to_string_lossy();
    if normalized.is_empty() || normalized.contains('?') {
        return Ok(false);
    }
    let spaced = re!(r#"[\s.,!;:()"—–-]+"#, "gu").replace(&normalized, " ")?;
    let words: Vec<&str> = sb_js::trim(&spaced)
        .split(' ')
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || words.len() > PLAN_APPROVAL_MAX_WORDS {
        return Ok(false);
    }
    if !words
        .iter()
        .all(|w| PLAN_APPROVAL_WORDS.contains(w) || PLAN_APPROVAL_FILLER.contains(w))
    {
        return Ok(false);
    }
    if words.iter().any(|w| PLAN_APPROVAL_WORDS.contains(w)) {
        return Ok(true);
    }
    Ok(PLAN_APPROVAL_PHRASES.iter().any(|(first, second)| {
        words
            .iter()
            .enumerate()
            .any(|(i, w)| w == first && words.get(i + 1) == Some(second))
    }))
}

#[derive(Default)]
pub struct InteractionPolicyStateMachine {
    gates: HashMap<String, InteractionGateState>,
}

impl InteractionPolicyStateMachine {
    pub fn new() -> Self {
        Self::default()
    }

    /// `requested_by` is the identity key of the user whose request produced the plan.
    pub fn require_plan_review(
        &mut self,
        chat_id: &str,
        reason: &JsString,
        plan_text: Option<&JsString>,
        requested_by: &str,
    ) {
        let existing = self.gates.get(chat_id).and_then(|g| g.plan_text.clone());
        let plan_text = plan_text.map(trim).filter(|t| !t.is_empty()).or(existing);
        let reason = Some(trim(reason))
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "user explicitly asked to review a plan first".into());
        self.gates.insert(
            chat_id.to_owned(),
            InteractionGateState {
                kind: PLAN_REVIEW_REQUIRED,
                reason,
                requested_at: sb_rt::date_now(),
                blocks_write: true,
                plan_text,
                requested_by: requested_by.to_owned(),
            },
        );
    }

    pub fn clear(&mut self, chat_id: &str) {
        self.gates.remove(chat_id);
    }

    pub fn get(&self, chat_id: &str) -> Option<&InteractionGateState> {
        self.gates.get(chat_id)
    }

    /// `sender_key` is the identity key of the message's author.
    pub fn note_user_message(
        &mut self,
        chat_id: &str,
        text: &JsString,
        sender_key: &str,
    ) -> Result<Option<InteractionGateState>, JsError> {
        let Some(gate) = self.gates.get(chat_id) else {
            return Ok(None);
        };
        if sender_key == gate.requested_by && is_plan_approval_message(text)? {
            return Ok(self.gates.remove(chat_id));
        }
        Ok(None)
    }

    /// The caller decides what a write is; this only asks whether a gate is parked.
    pub fn get_write_block(
        &self,
        chat_id: &str,
        is_write_operation: bool,
    ) -> Option<InteractionWriteBlock> {
        if !is_write_operation {
            return None;
        }
        let gate = self.gates.get(chat_id).filter(|g| g.blocks_write)?;
        Some(InteractionWriteBlock {
            kind: gate.kind,
            reason: gate.reason.clone(),
        })
    }
}
