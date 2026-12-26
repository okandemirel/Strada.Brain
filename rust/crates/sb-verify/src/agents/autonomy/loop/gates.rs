//! The gates a run raises, and when they repeat.

use sb_js::{JsError, JsString, to_lower_case};

use super::ControlLoopTracker;
use crate::agents::autonomy::review_text::js;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlLoopGateKind {
    ClarificationInternalContinue,
    VisibilityInternalContinue,
    ReflectionContinue,
    VerifierContinue,
    VerifierReplan,
}

impl ControlLoopGateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClarificationInternalContinue => "clarification_internal_continue",
            Self::VisibilityInternalContinue => "visibility_internal_continue",
            Self::ReflectionContinue => "reflection_continue",
            Self::VerifierContinue => "verifier_continue",
            Self::VerifierReplan => "verifier_replan",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlLoopGateEvent {
    pub kind: ControlLoopGateKind,
    pub reason: Option<JsString>,
    pub gate: Option<JsString>,
    pub iteration: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlLoopTrigger {
    pub fingerprint: String,
    pub same_fingerprint_count: usize,
    pub recent_gate_count: usize,
    pub recovery_episode: u32,
    pub reason: String,
    pub latest_reason: Option<JsString>,
}

pub(super) struct StoredGateEvent {
    pub(super) event: ControlLoopGateEvent,
    pub(super) fingerprint: String,
}

impl ControlLoopTracker {
    pub fn record_gate(
        &mut self,
        event: ControlLoopGateEvent,
    ) -> Result<Option<ControlLoopTrigger>, JsError> {
        let fingerprint =
            normalize_fingerprint(event.kind, event.reason.as_ref(), event.gate.as_ref())?;
        let (kind, iteration, reason) = (event.kind, event.iteration, event.reason.clone());
        self.events.push(StoredGateEvent {
            event,
            fingerprint: fingerprint.clone(),
        });
        self.consecutive_no_tool_gates += 1;
        self.prune(iteration);

        let live = self.events.get(self.prune_index..).unwrap_or_default();
        let live_count = live.len();
        let episode = |key: &str| self.recovery_episodes.get(key).copied().unwrap_or(0);
        let trigger = |same: usize, recent: usize, why: &str| ControlLoopTrigger {
            fingerprint: fingerprint.clone(),
            same_fingerprint_count: same,
            recent_gate_count: recent,
            recovery_episode: episode(&fingerprint),
            reason: why.to_owned(),
            latest_reason: reason.clone(),
        };

        // Stale analysis: consecutive gates without any tool execution.
        if f64::from(self.consecutive_no_tool_gates) >= self.stale_analysis_threshold {
            let same = self.consecutive_no_tool_gates as usize;
            return Ok(Some(trigger(same, live_count, "stale_analysis_loop")));
        }

        // Read-only stall, judged by the same rule `read_only_stall` applies.
        if let Some(stall) = self.read_only_stall() {
            return Ok(Some(ControlLoopTrigger {
                fingerprint: "read_only_stall".into(),
                same_fingerprint_count: stall.calls as usize,
                recent_gate_count: live_count,
                recovery_episode: episode("read_only_stall"),
                reason: format!(
                    "{} This suggests the agent is stuck analyzing without making progress.",
                    stall.reason
                ),
                latest_reason: None,
            }));
        }

        let same = live
            .iter()
            .filter(|e| {
                e.fingerprint == fingerprint && e.event.iteration >= iteration - self.fp_window
            })
            .count();
        if same as f64 >= self.same_fingerprint_threshold(kind) {
            return Ok(Some(trigger(same, live_count, "same_fingerprint_repeated")));
        }

        let recent = live
            .iter()
            .filter(|e| e.event.iteration >= iteration - self.density_window)
            .count();
        if recent as f64 >= self.density_threshold {
            return Ok(Some(trigger(same, recent, "internal_gate_density")));
        }
        Ok(None)
    }

    /// Stops at the first event still in the window; the dead prefix goes once it is over half.
    fn prune(&mut self, current_iteration: f64) {
        let min = current_iteration - self.density_window;
        while self
            .events
            .get(self.prune_index)
            .is_some_and(|e| e.event.iteration < min)
        {
            self.prune_index += 1;
        }
        if self.prune_index > 0 && self.prune_index as f64 > self.events.len() as f64 / 2.0 {
            self.events.drain(..self.prune_index);
            self.prune_index = 0;
        }
    }

    fn same_fingerprint_threshold(&self, kind: ControlLoopGateKind) -> f64 {
        if self.has_custom_fp_threshold {
            return self.fp_threshold;
        }
        match kind {
            ControlLoopGateKind::ClarificationInternalContinue
            | ControlLoopGateKind::VisibilityInternalContinue
            | ControlLoopGateKind::VerifierContinue => 3.0,
            _ => self.fp_threshold,
        }
    }
}

fn normalize_fingerprint(
    kind: ControlLoopGateKind,
    reason: Option<&JsString>,
    gate: Option<&JsString>,
) -> Result<String, JsError> {
    let filled = |t: Option<&JsString>| t.filter(|t| !t.is_empty()).cloned();
    let summary = summarize_text(
        &filled(reason)
            .or_else(|| filled(gate))
            .unwrap_or_else(|| "no-reason".into()),
    )?;
    let signature = gate_signature(gate)?;
    let kind = kind.as_str();
    Ok(if signature.is_empty() {
        format!("{kind}:{summary}")
    } else {
        format!("{kind}:{summary}|{signature}")
    })
}

/// What a gate is, apart from its prose: the tags that open its paragraphs and the names of the
/// verifier checks it lists.
fn gate_signature(gate: Option<&JsString>) -> Result<String, JsError> {
    let Some(gate) = gate.filter(|g| !g.is_empty()) else {
        return Ok(String::new());
    };
    // The patterns only find ASCII names, so a lone surrogate reads as any other letter.
    let gate = gate.to_string_lossy();
    let mut parts: Vec<String> = Vec::new();
    let mut add = |part: String| {
        if !parts.contains(&part) {
            parts.push(part);
        }
    };
    let tag = re!(
        r"(?:^|\n\n|Required verifier actions:\n)\s*\[([A-Z][A-Z0-9 .:#×_-]{1,60})\]",
        "gu"
    );
    for found in tag.all(&gate)? {
        if let Some(name) = crate::re::group(&found, 1) {
            add(to_lower_case(sb_js::trim(&name)));
        }
    }
    let checks = re!(
        r"(?:^|\n)Failed verifier checks:\n((?:- [^\n]*(?:\n|$))+)",
        "u"
    )
    .group(&gate)?
    .unwrap_or_default();
    for found in re!(r"^- ([a-z0-9][a-z0-9_-]*):", "gmu").all(&checks)? {
        if let Some(name) = crate::re::group(&found, 1) {
            add(name);
        }
    }
    parts.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok(parts.join(","))
}

fn summarize_text(text: &JsString) -> Result<String, JsError> {
    let lowered = to_lower_case(&js!(text).to_string_lossy());
    let spaced = re!(r"\s+", "g").replace(&lowered, " ")?;
    let plain = re!(r"[^a-z0-9 _-]+", "g").replace(&spaced, " ")?;
    let trimmed = sb_js::trim(&plain);
    Ok(trimmed.get(..160).unwrap_or(trimmed).to_owned())
}
