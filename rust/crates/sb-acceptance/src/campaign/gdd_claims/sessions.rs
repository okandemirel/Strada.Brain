//! The sessions a play-through finished, and whether two of them showed the same content.

use sb_js::{JsString, trim_units};

use crate::campaign::types::{PlaythroughEvidence, PlaythroughSession};

/// `Number.isInteger(x)` of an optional number.
pub(super) fn integer(x: Option<f64>) -> Option<f64> {
    x.filter(|n| n.is_finite() && n.fract() == 0.0)
}

/// Whether a session must END to count. An endless or sandbox game states no win or lose
/// condition, so every one of its sessions correctly reports no outcome. `opts` of
/// `finishedSessionIndices`; unset means required.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutcomeRule {
    pub outcome_required: Option<bool>,
}

/// The DISTINCT sessions a play-through actually finished.
pub fn finished_session_indices(
    playthrough: Option<&PlaythroughEvidence>,
    opts: OutcomeRule,
) -> Vec<f64> {
    let outcome_required = opts.outcome_required != Some(false);
    let catalog = playthrough.and_then(|p| p.session_count).unwrap_or(0.0);
    let sessions: &[PlaythroughSession] = playthrough
        .and_then(|p| p.sessions.as_deref())
        .unwrap_or_default();
    let mut seen: Vec<f64> = Vec::new();
    for session in sessions {
        // AN OUTCOME IT REACHED, stated.
        if outcome_required && session.reached_outcome == Some(false) {
            continue;
        }
        // A SESSION WHOSE CONTENT NOBODY COULD IDENTIFY certifies no level.
        if session.identity_verified != Some(true) {
            continue;
        }
        // …AND CONSISTENT WITH ITSELF.
        if let Some(observed) = session.observed_index
            && observed > 0.0
            && Some(observed) != session.index
        {
            continue;
        }
        let outcome = session.outcome.as_ref().map(JsString::units);
        let outcome = JsString::from_units(trim_units(outcome.unwrap_or_default()).to_vec());
        // A REFUSED session is not a session played under ANY contract.
        if outcome == "Refused" {
            continue;
        }
        if outcome_required && (outcome.is_empty() || outcome == "None") {
            continue;
        }
        let Some(index) = integer(session.index) else {
            continue;
        };
        // `Math.max` of a NaN is NaN, and nothing is greater than it.
        let limit = if catalog.is_nan() {
            catalog
        } else {
            catalog.max(1.0)
        };
        if index < 1.0 || index > limit {
            continue;
        }
        if integer(session.actions).is_none_or(|a| a <= 0.0) {
            continue;
        }
        if !seen.contains(&index) {
            seen.push(index);
        }
    }
    seen.sort_by(f64::total_cmp);
    seen
}

#[derive(Clone, Debug, PartialEq)]
pub struct SharedContent {
    pub fingerprint: JsString,
    pub indices: Vec<f64>,
}

/// Did the runner see the SAME content for sessions it played as different levels? Evidence, not
/// proof: it never removes a session.
pub fn sessions_shared_content(
    sessions: Option<&[PlaythroughSession]>,
    counted: &[f64],
) -> Option<SharedContent> {
    let mut by_print: Vec<(&JsString, Vec<f64>)> = Vec::new();
    for s in sessions.unwrap_or_default() {
        let Some(print) = s.content_fingerprint.as_ref().filter(|p| !p.is_empty()) else {
            continue;
        };
        let Some(index) = integer(s.index).filter(|i| counted.contains(i)) else {
            continue;
        };
        match by_print.iter_mut().find(|(p, _)| *p == print) {
            Some((_, indices)) => {
                if !indices.contains(&index) {
                    indices.push(index);
                }
            }
            None => by_print.push((print, vec![index])),
        }
    }
    by_print
        .into_iter()
        .find(|(_, indices)| indices.len() > 1)
        .map(|(fingerprint, mut indices)| {
            indices.sort_by(f64::total_cmp);
            SharedContent {
                fingerprint: fingerprint.clone(),
                indices,
            }
        })
}
