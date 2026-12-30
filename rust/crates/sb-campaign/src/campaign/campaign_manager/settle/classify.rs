//! What a settle's proofs say: capability gaps, unmeasurable proofs, the identity of a failure.

use std::collections::HashMap;

use sb_acceptance::campaign::scope_types::Judgement;
use sb_js::{JsError, JsString, trim_units};

use super::super::player_verification::unmeasurable_proof;
use crate::re::{Rx, js_regex};
use crate::units::{includes, js, lower, sl, units};

js_regex!(
    CAPABILITY_GAP,
    r"EVIDENCE UNAVAILABLE — no tool for it in this run: ([^\n]{1,200})",
    ""
);
js_regex!(DIGITS, r"[0-9]+", "g");
js_regex!(COLON_OR_PAREN, r"[:(]", "");

/// The capability gap a node reported, out of its FULL output.
pub fn capability_gap_in(output: &JsString) -> Result<Option<JsString>, JsError> {
    Ok(CAPABILITY_GAP
        .exec(output.units())?
        .and_then(|m| m.group(output.units(), 1).map(|g| js(g.to_vec()))))
}

/// Do the delivery proofs describe two different trees?
pub fn proofs_span_two_revisions(before: &str, after: &str) -> bool {
    !before.is_empty() && !after.is_empty() && before != after
}

/// Does this round's shortfall include a proof absent TOOLING explains?
pub fn has_unmeasurable_proof(missing_proofs: &[JsString]) -> Result<bool, JsError> {
    for proof in missing_proofs {
        if unmeasurable_proof(proof.units())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Self-revivals spent on a proof this machine cannot produce before asking a person.
pub const MAX_UNMEASURABLE_REVIVES: f64 = 2.0;

/// One scope measurement and its verdict.
#[derive(Clone, Debug)]
pub struct ScopeMeasurement {
    pub judgement: Judgement,
    /// The revision results were bound to (`treeForClosure().forClosure`).
    pub revision: String,
    /// Failure messages by test name, for the bounce.
    pub failures: HashMap<String, JsString>,
}

/// Delivery rounds spent on the SAME missing proofs before the campaign asks a person.
pub const MAX_DELIVERY_REVIVES: f64 = 3.0;
/// The hard ceiling on delivery rounds, whatever their identity.
pub const MAX_DELIVERY_ROUNDS_TOTAL: f64 = 12.0;

/// WHICH PROOFS are missing, as kinds rather than as sentences.
pub fn proof_signature(
    missing_proofs: &[JsString],
    structure_refused: bool,
    compile_broken: bool,
) -> Result<JsString, JsError> {
    let mut kinds: Vec<Vec<u16>> = Vec::new();
    let mut add = |kind: Vec<u16>| {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    };
    for proof in missing_proofs {
        let text = lower(proof.units());
        let has = |needle: &str| includes(&text, needle);
        if has("no test run") || has("test verifier") {
            add(units("tests-not-run"));
        } else if has("filtered") {
            add(units("tests-filtered"));
        } else if has("does not compile") {
            add(units("compile-broken"));
        } else if has("compile check did not run") {
            add(units("compile-not-run"));
        } else if has("player build failed") {
            add(units("build-failed"));
        } else if has("player build did not run") {
            add(units("build-not-run"));
        }
        // THE PLAYER's own play, before the editor's.
        else if has("inside the built player") {
            add(units(&format!(
                "player-broken:{}",
                playthrough_failure_tag(&text)
            )));
        } else if has("built player was never played") {
            add(units("player-not-played"));
        } else if has("play-through") || has("playthrough") {
            add(units(&format!(
                "playthrough:{}",
                playthrough_failure_tag(&text)
            )));
        } else if has("gdd could not be read") {
            add(units("gdd-unreadable"));
        } else if has("fps") || has("level count") || has("claim") {
            add(units("gdd-claims"));
        } else {
            // A proof whose wording this list does not know is identified by its first few
            // words rather than by its numbers.
            let numberless = DIGITS.sub(&text, "#")?;
            let head = COLON_OR_PAREN
                .split(&numberless)?
                .into_iter()
                .next()
                .unwrap_or_default();
            let head = trim_units(&head);
            add(sl(head, 0, 40).to_vec());
        }
    }
    // …and the two refusals that never travelled in missingProofs.
    if structure_refused {
        add(units("structure-refused"));
    }
    if compile_broken {
        add(units("compile-broken"));
    }
    kinds.sort();
    let joined = kinds.join(units(" | ").as_slice());
    let cut = sl(&joined, 0, 400);
    Ok(if cut.is_empty() {
        JsString::from("none-named")
    } else {
        js(cut.to_vec())
    })
}

/// HOW a play-through failed, as a word rather than a sentence.
pub(crate) fn playthrough_failure_tag(text: &[u16]) -> &'static str {
    let has = |needle: &str| includes(text, needle);
    if has("refused") || has("never started") || has("did not start") {
        "not-started"
    } else if has("took no action") || has("no action") {
        "no-actions"
    } else if has("no frame") || has("captured 0") {
        "no-frames"
    } else if has("never ended") || has("no outcome") || has("reached no outcome") {
        "no-outcome"
    } else if has("not registered") || has("driver") {
        "no-driver"
    } else if has("no verdict") || has("left no") {
        "no-verdict"
    } else {
        "other"
    }
}
