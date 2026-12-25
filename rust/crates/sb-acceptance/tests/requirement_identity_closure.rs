//! `campaign/requirement-identity-closure.test.ts`: the cases about the identity itself. What
//! they assert of `requirementKey`, the planner and the manager is left to those units
//! (`ported-tests.txt`).

#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use sb_acceptance::campaign::requirement_identity::*;

const REV_PROVEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const MUST_DIFFER: &[(&str, &str, &str)] = &[
    ("operator", "Score < 10", "Score > 10"),
    ("operator", "Score >= 10", "Score > 10"),
    ("sign", "Set gravity = -10", "Set gravity = 10"),
    ("sign", "Set gravity = -10", "Set gravity = +10"),
    ("sign", "The score may go to -5", "The score may go to 5"),
    (
        "sign at the start",
        "-10 gravity is the floor",
        "10 gravity is the floor",
    ),
    (
        "approximation ~",
        "~60 fps in the built player",
        "60 fps in the built player",
    ),
    (
        "approximation ≈",
        "≈60 fps in the built player",
        "60 fps in the built player",
    ),
    ("digit after letters", "Support WebGL1", "Support WebGL2"),
    (
        "digit after letters",
        "The Ch2 Gull must spawn",
        "The Ch4 Gull must spawn",
    ),
    (
        "digit after letters",
        "Use HDRP2 for the render pipeline",
        "Use HDRP for the render pipeline",
    ),
    ("percentage", "Drop rate: 5%", "Drop rate: 5"),
    ("percentage", "Crit chance 25%", "Crit chance 20%"),
    (
        "multiplier",
        "2× damage on a critical hit",
        "2 damage on a critical hit",
    ),
    (
        "degree",
        "Rotate the turret 90° per second",
        "Rotate the turret 90 per second",
    ),
    (
        "currency",
        "The starter pack costs $5",
        "The starter pack costs 5",
    ),
    ("postfix +", "60+ fps", "60 fps"),
    ("unit", "The boot takes 10s", "The boot takes 10ms"),
    ("range", "Spawn 10-20 enemies", "Spawn 10-30 enemies"),
    ("figure", "12 levels", "13 levels"),
    ("short subject", "Enable AI", "Enable UI"),
    ("preposition", "Save progress to disk", "Save progress disk"),
    (
        "negation",
        "The boss is defeated",
        "The boss is not defeated",
    ),
    (
        "added clause",
        "Save progress across restarts",
        "Save progress across restarts and to the cloud",
    ),
    (
        "fresh diagnosis",
        "Shop: absent",
        "Shop: the UI shell exists but nothing sells",
    ),
];

const MUST_MATCH: &[(&str, &str, &str)] = &[
    (
        "markdown decoration",
        "Save progress across restarts: absent",
        "- **Saving progress across restarts.**",
    ),
    ("verdict suffix", "Shop: absent", "shop"),
    (
        "copula and modal",
        "The shop must be implemented",
        "The shop is implemented",
    ),
    (
        "run tail",
        "Boss fight: absent, attempt 2",
        "Boss fight: absent",
    ),
    ("case and spacing", "Score < 10", "score  <  10."),
    (
        "decoration on a short subject",
        "- **Enable AI**",
        "Enable AI: absent",
    ),
    (
        "run tail on a figure",
        "The game runs at 60 fps",
        "the game runs at 60 fps, attempt 3",
    ),
    ("redundant plus", "Set gravity = +10", "Set gravity = 10"),
    (
        "joining hyphen",
        "Auto-save every level",
        "Auto save every level",
    ),
    (
        "joining hyphen",
        "The level-10 boss must be defeatable",
        "The level 10 boss must be defeatable",
    ),
    ("strikethrough", "~~Shop~~", "Shop"),
    ("list marker", "- 10 levels", "10 levels"),
    ("numbered list marker", "1. 10 levels", "10 levels"),
    (
        "camelCase",
        "SaveSystem must persist",
        "Save System must persist",
    ),
    ("thousands separator", "6,400 shells", "6.400 shells"),
    ("inflection", "The game restarts", "The game restart"),
];

fn gdd(sha: char, revision: f64) -> Option<GddRevision> {
    Some(GddRevision {
        sha256: Some(sha.to_string().repeat(64)),
        revision: Some(revision),
    })
}

fn before(text: &str) -> Vec<RequirementIdentity> {
    reconcile_requirements(&ReconcileInput {
        texts: vec![text.into()],
        gdd: gdd('c', 1.0),
        ..ReconcileInput::default()
    })
    .unwrap()
    .identities
}

/// The proven "13 levels" and the "20 levels" that revision 2 reopened it as.
#[test]
fn a_reopened_requirement_keeps_its_lineage_and_not_its_content() {
    let closed = before("Level count: 13 levels");
    let reopened = after(&closed, "Level count: 20 levels", None);
    assert_eq!(reopened.reopened, Some(true));
    assert_eq!(reopened.lineage, closed[0].lineage);
}

#[test]
fn a_stamped_requirement_carries_its_id_in_the_encoded_string() {
    for text in ["Shop: absent", "The player can win a session"] {
        let encoded = encode_requirement(&before(text)[0]).unwrap();
        assert!(encoded.to_string_lossy().contains("rid:"));
    }
}

#[test]
fn a_cosmetic_rewording_of_a_proven_requirement_carries_its_evidence() {
    let got = after(
        &before("Save progress across restarts: absent"),
        "Saving progress across restarts",
        Some(REV_PROVEN),
    );
    assert_eq!(got.evidence_carried, Some(true));
}

/// `text` at revision 2, against `before` with its requirement proven.
fn after(before: &[RequirementIdentity], text: &str, at: Option<&str>) -> RequirementIdentity {
    identify_requirements(&ReconcileInput {
        previous: before.to_vec(),
        texts: vec![text.into()],
        gdd: gdd('d', 2.0),
        proven: HashSet::from([before[0].id.clone()]),
        proven_at_revision: at.map(str::to_string),
    })
    .unwrap()
    .result
    .identities
    .remove(0)
}

#[test]
fn different_asks_never_share_a_content_fingerprint() {
    for (class, a, b) in MUST_DIFFER {
        assert_ne!(
            content_fingerprint(a).unwrap(),
            content_fingerprint(b).unwrap(),
            "{class}: {a} ↔ {b}"
        );
    }
}

#[test]
fn one_ask_written_twice_shares_one_content_fingerprint() {
    for (class, a, b) in MUST_MATCH {
        assert_eq!(
            content_fingerprint(a).unwrap(),
            content_fingerprint(b).unwrap(),
            "{class}: {a} ↔ {b}"
        );
    }
}

#[test]
fn every_row_is_a_pair_of_distinct_wordings() {
    for (_, a, b) in MUST_DIFFER.iter().chain(MUST_MATCH) {
        assert_ne!(a, b);
    }
    assert!(MUST_DIFFER.len() > 20);
    assert!(MUST_MATCH.len() > 12);
}

#[test]
fn a_proven_requirements_evidence_is_never_inherited_by_a_different_short_token_ask() {
    let got = after(&before("Enable AI"), "Enable UI", None);
    assert_ne!(got.evidence_carried, Some(true));
}

#[test]
fn an_operator_flip_reopens_the_requirement_instead_of_inheriting_its_proof() {
    let got = after(
        &before("Score < 10 ends the session"),
        "Score > 10 ends the session",
        None,
    );
    assert_ne!(got.evidence_carried, Some(true));
    assert_eq!(got.reopened, Some(true));
}

#[test]
fn a_version_digit_does_the_same() {
    let got = after(
        &before("Support WebGL1"),
        "Support WebGL2",
        Some(REV_PROVEN),
    );
    assert_ne!(got.evidence_carried, Some(true));
    assert_eq!(got.reopened, Some(true));
}

#[test]
fn a_proven_requirement_whose_sign_flipped_is_reopened_never_carried() {
    let got = after(
        &before("Set gravity = -10"),
        "Set gravity = 10",
        Some(REV_PROVEN),
    );
    assert_ne!(got.evidence_carried, Some(true));
    assert_eq!(got.reopened, Some(true));
}

#[test]
fn a_cosmetic_rewording_of_the_same_signed_ask_still_carries_its_evidence() {
    let got = after(
        &before("Gravity is set to -10"),
        "Gravity must be set to -10",
        Some(REV_PROVEN),
    );
    assert_eq!(got.evidence_carried, Some(true));
}
