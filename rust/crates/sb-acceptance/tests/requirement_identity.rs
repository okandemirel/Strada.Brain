//! `campaign/requirement-identity.test.ts`. The `isCosmeticRewording` cases assert its rule on
//! `content_fingerprint`, which is all that function compared.

#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use sb_acceptance::campaign::requirement_identity::*;
use sb_js::JsString;

const SHA1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const SHA2: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn normal(text: &str) -> String {
    normalize_wording(text).unwrap()
}
fn tokens(text: &str) -> Vec<String> {
    content_tokens(text).unwrap()
}
fn content(text: &str) -> String {
    content_fingerprint(text).unwrap()
}
fn id(text: &str, ordinal: f64) -> String {
    mint_requirement_id(text, ordinal).unwrap()
}
fn owned(texts: &[&str]) -> Vec<String> {
    texts.iter().map(ToString::to_string).collect()
}
fn gdd(sha: &str, revision: f64) -> Option<GddRevision> {
    Some(GddRevision {
        sha256: Some(sha.to_string()),
        revision: Some(revision),
    })
}
fn proven(identity: &RequirementIdentity) -> HashSet<String> {
    HashSet::from([identity.id.clone()])
}
fn reconcile(input: ReconcileInput) -> ReconcileResult {
    reconcile_requirements(&input).unwrap()
}
fn identify(input: ReconcileInput) -> Identified {
    identify_requirements(&input).unwrap()
}
fn texts(list: &[&str]) -> ReconcileInput {
    ReconcileInput {
        texts: list.iter().map(|&t| t.into()).collect(),
        ..ReconcileInput::default()
    }
}

#[test]
fn drops_the_decoration_a_document_editor_adds_without_changing_the_ask() {
    let plain = normal("Save progress across restarts");
    assert_eq!(normal("  - **Save  Progress   across restarts.**  "), plain);
    assert_eq!(normal("3. Save progress across restarts"), plain);
    assert_eq!(normal("> `Save progress across restarts`"), plain);
}

#[test]
fn drops_the_audits_verdict_suffix_and_a_run_specific_tail_not_the_ask() {
    assert_eq!(normal("Shop: absent"), "shop");
    assert_eq!(normal("Shop: no milestone implemented it"), "shop");
    assert_eq!(normal("Shop: absent, attempt 3"), "shop");
    assert_eq!(normal("Level count: 13 levels"), "level count: 13 levels");
}

#[test]
fn splits_camel_case_before_folding_case() {
    assert_eq!(
        wording_fingerprint("SaveSystem persists").unwrap(),
        wording_fingerprint("Save System persists").unwrap()
    );
}

#[test]
fn keeps_numbers_and_negations_verbatim_and_stems_the_rest() {
    assert_eq!(
        tokens("Save progress across restarts: absent"),
        ["sav", "progress", "across", "restart"]
    );
    assert_eq!(tokens("12 levels"), ["12", "level"]);
    assert_eq!(
        tokens("The boss is not defeated"),
        ["boss", "not", "defeat"]
    );
    assert_eq!(tokens("6,400 shells"), tokens("6.400 shells"));
    assert_eq!(tokens("6,400 shells")[0], "6400");
    assert!(tokens("loads in 2.5 seconds").contains(&"2.5".to_string()));
}

#[test]
fn uses_the_same_stemmer_as_the_evidence_matcher() {
    assert_eq!(stem_word("restarts"), "restart");
    assert_eq!(tokens("Saving progress"), tokens("Save progress"));
}

#[test]
fn cosmetic_rewordings() {
    for (a, b) in [
        (
            "Save progress across restarts: absent",
            "- **Saving progress across restarts.**",
        ),
        ("Shop: absent", "shop"),
        ("The shop must be implemented", "The shop is implemented"),
        ("12 levels: absent", "12 Levels"),
        ("Boss fight: absent, attempt 2", "Boss fight: absent"),
    ] {
        assert_eq!(content(a), content(b), "{a} ↔ {b}");
    }
}

#[test]
fn substantive_rewordings() {
    for (a, b) in [
        ("12 levels", "13 levels"),
        ("Level count: 13 levels", "Level count: 20 levels"),
        (
            "Save progress across restarts",
            "Save progress across restarts and to the cloud",
        ),
        ("The boss is defeated", "The boss is not defeated"),
        ("Save progress", "Load progress"),
        ("Save progress to disk", "Save progress from disk"),
        (
            "Shop: absent",
            "Shop: the UI shell exists but nothing sells",
        ),
    ] {
        assert_ne!(content(a), content(b), "{a} ↔ {b}");
    }
}

#[test]
fn never_judges_two_contentless_requirements_the_same_one() {
    assert!(tokens("???").is_empty());
    assert_ne!(content("???"), content("—"));
    assert!(content("???").starts_with("exact:"));
}

#[test]
fn is_derived_from_position_and_the_wording_fingerprint_deterministically() {
    assert_eq!(id("Shop: absent", 1.0), id("Shop: absent", 1.0));
    let first = id("Shop: absent", 1.0);
    let hex = first.strip_prefix("req-001-").unwrap();
    assert_eq!(hex.chars().count(), 12);
    assert!(hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert_ne!(id("Shop: absent", 2.0), first);
}

#[test]
fn is_never_the_id_of_a_different_requirement_even_at_the_same_position() {
    assert_ne!(id("Boss Alpha: absent", 1.0), id("Boss Beta: absent", 1.0));
    let alpha = id("Boss Alpha: absent", 1.0);
    assert!(alpha.ends_with(&wording_fingerprint("Boss Alpha: absent").unwrap()));
    assert!(!alpha.ends_with(&wording_fingerprint("Boss Beta: absent").unwrap()));
}

#[test]
fn gives_two_requirements_with_identical_wording_distinct_ids_in_one_revision() {
    let result = identify(texts(&["Shop: absent", "Shop: absent"])).result;
    assert_ne!(result.identities[0].id, result.identities[1].id);
}

#[test]
fn round_trips_the_identity_through_the_persisted_string() {
    let identity = RequirementIdentity {
        id: "req-003-0123456789ab".to_string(),
        text: "Save progress across restarts: absent".into(),
        lineage: "req-001-ffffffffffff".to_string(),
        gdd_sha256: Some(SHA1.to_string()),
        gdd_revision: Some(4.0),
        supersedes: Some(owned(&["req-001-ffffffffffff"])),
        evidence_carried: Some(true),
        ..RequirementIdentity::default()
    };
    let encoded = encode_requirement(&identity).unwrap();
    assert_eq!(
        decode_requirement(&encoded).unwrap().identity,
        Some(identity)
    );
    assert!(encoded.to_string_lossy().contains(SHA1));
}

/// The audit cuts what a model wrote at 300 units, which can leave half a surrogate pair.
#[test]
fn keeps_half_a_surrogate_pair_at_the_end_of_a_cut_requirement() {
    let cut = JsString::from(format!("{}😀 more", "x".repeat(299))).slice(0, Some(300));
    let got = identify(ReconcileInput {
        texts: vec![cut.clone()],
        ..ReconcileInput::default()
    });
    assert_eq!(got.encoded[0].units()[299], 0xd83d);
    assert_eq!(requirement_text(&got.encoded[0]).unwrap(), cut);
    let read = decode_requirement(&got.encoded[0]).unwrap();
    assert_eq!(read.identity, Some(got.result.identities[0].clone()));
}

/// Unicode 18 gives U+209D a compatibility form; Node 26.15 has Unicode 17.
#[test]
fn leaves_a_code_point_that_node_does_not_assign_as_it_is() {
    assert_eq!(normal("Level\u{209d} ﬁle"), "level\u{209d} file");
}

#[test]
fn hands_back_the_text_alone_for_a_person_a_worker_or_a_model() {
    let encoded = encode_requirement(&RequirementIdentity {
        id: "req-001-0123456789ab".to_string(),
        text: "Shop: absent".into(),
        lineage: "req-001-0123456789ab".to_string(),
        ..RequirementIdentity::default()
    })
    .unwrap();
    assert_eq!(requirement_text(&encoded).unwrap(), "Shop: absent");
    assert_eq!(requirement_text("Shop: absent").unwrap(), "Shop: absent");
    assert!(
        decode_requirement("Shop: absent")
            .unwrap()
            .identity
            .is_none()
    );
    let ids: Vec<String> = decode_identities(&["Shop: absent".into(), encoded])
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, ["req-001-0123456789ab"]);
}

#[test]
fn is_stable_across_calls_so_a_persisted_requirement_keys_the_same_every_round() {
    let first = identify(ReconcileInput {
        gdd: gdd(SHA1, 1.0),
        ..texts(&["Shop: absent", "Boss: absent"])
    });
    let second = identify(ReconcileInput {
        previous: first.result.identities.clone(),
        gdd: gdd(SHA2, 2.0),
        ..texts(&["Boss: absent", "Shop: absent"])
    });
    let mut a = second.encoded;
    let mut b = first.encoded;
    a.sort();
    b.sort();
    assert_eq!(a, b);
}

fn revision_one() -> Vec<RequirementIdentity> {
    reconcile(ReconcileInput {
        gdd: gdd(SHA1, 1.0),
        ..texts(&[
            "Shop: absent",
            "Save progress across restarts: absent",
            "Level count: 13 levels",
        ])
    })
    .identities
}

/// Revision 2 against `before`.
fn revision_two(
    before: &[RequirementIdentity],
    list: &[&str],
    proven: HashSet<String>,
) -> ReconcileResult {
    reconcile(ReconcileInput {
        previous: before.to_vec(),
        gdd: gdd(SHA2, 2.0),
        proven,
        ..texts(list)
    })
}

fn ids(identities: &[RequirementIdentity]) -> Vec<&str> {
    identities.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn keeps_the_id_and_the_originating_gdd_revision_when_the_wording_did_not_change() {
    let before = revision_one();
    let after = revision_two(
        &before,
        &[
            "Shop: absent",
            "Save progress across restarts: absent",
            "Level count: 13 levels",
        ],
        proven(&before[0]),
    );
    assert_eq!(ids(&after.identities), ids(&before));
    assert_eq!(after.identities[0].gdd_sha256.as_deref(), Some(SHA1));
    assert_eq!(after.identities[0].gdd_revision, Some(1.0));
    assert!(after.reopened.is_empty());
}

#[test]
fn carries_a_proven_requirements_evidence_across_a_cosmetic_rewording() {
    let before = revision_one();
    let after = revision_two(
        &before,
        &[
            "Shop: absent",
            "- **Saving progress across restarts.**",
            "Level count: 13 levels",
        ],
        proven(&before[1]),
    );
    let reworded = &after.identities[1];
    assert_ne!(reworded.id, before[1].id);
    assert_eq!(reworded.supersedes, Some(vec![before[1].id.clone()]));
    assert_eq!(reworded.lineage, before[1].lineage);
    assert_eq!(reworded.evidence_carried, Some(true));
    assert_eq!(reworded.reopened, None);
    assert_eq!(reworded.gdd_sha256.as_deref(), Some(SHA2));
    assert_eq!(reworded.gdd_revision, Some(2.0));
}

#[test]
fn carries_nothing_when_the_cosmetically_reworded_requirement_was_never_proven() {
    let before = revision_one();
    let after = revision_two(
        &before,
        &[
            "Shop: absent",
            "Saving progress across restarts",
            "Level count: 13 levels",
        ],
        HashSet::new(),
    );
    assert_eq!(
        after.identities[1].supersedes,
        Some(vec![before[1].id.clone()])
    );
    assert_eq!(after.identities[1].evidence_carried, None);
}

#[test]
fn reopens_a_proven_requirement_whose_figure_changed() {
    let before = revision_one();
    let after = revision_two(
        &before,
        &[
            "Shop: absent",
            "Save progress across restarts: absent",
            "Level count: 20 levels",
        ],
        proven(&before[2]),
    );
    let changed = &after.identities[2];
    assert_ne!(changed.id, before[2].id);
    assert_eq!(changed.lineage, before[2].lineage);
    assert_eq!(changed.evidence_carried, None);
    assert_eq!(changed.reopened, Some(true));
    assert_eq!(ids(&after.reopened), [changed.id.as_str()]);
}

#[test]
fn reopens_a_proven_requirement_the_revision_rediagnosed() {
    let before = revision_one();
    let after = revision_two(
        &before,
        &[
            "Shop: the UI shell exists but nothing sells",
            "Save progress across restarts: absent",
            "Level count: 13 levels",
        ],
        proven(&before[0]),
    );
    assert_eq!(after.identities[0].lineage, before[0].lineage);
    assert_eq!(after.identities[0].evidence_carried, None);
    assert_eq!(after.identities[0].reopened, Some(true));
}

#[test]
fn links_a_positional_rewording_that_still_shares_the_ask() {
    let before = reconcile(texts(&["Storm boss spawns in the final wave: absent"])).identities;
    let after = reconcile(ReconcileInput {
        previous: before.clone(),
        proven: proven(&before[0]),
        ..texts(&["The storm boss must spawn during the final wave of the last level"])
    });
    let linked = &after.identities[0];
    assert_eq!(linked.lineage, before[0].lineage);
    assert_eq!(linked.supersedes, Some(vec![before[0].id.clone()]));
    assert_eq!(linked.evidence_carried, None);
    assert_eq!(linked.reopened, Some(true));
}

#[test]
fn mints_a_fresh_lineage_for_a_new_requirement_and_retires_a_dropped_one() {
    let before = revision_one();
    let after = revision_two(
        &before,
        &[
            "Shop: absent",
            "Save progress across restarts: absent",
            "Boss fight: absent",
        ],
        HashSet::new(),
    );
    let fresh = &after.identities[2];
    assert_eq!(fresh.supersedes, None);
    assert_eq!(fresh.lineage, fresh.id);
    assert_eq!(ids(&after.retired), [before[2].id.as_str()]);
}

#[test]
fn lets_only_one_new_wording_inherit_a_predecessor() {
    let before = reconcile(texts(&["Shop: absent"])).identities;
    let after = reconcile(ReconcileInput {
        previous: before.clone(),
        proven: proven(&before[0]),
        ..texts(&["A shop", "The shop"])
    });
    assert_eq!(
        after
            .identities
            .iter()
            .filter(|i| i.evidence_carried == Some(true))
            .count(),
        1
    );
    assert_eq!(after.identities[0].evidence_carried, Some(true));
    assert_eq!(after.identities[1].lineage, after.identities[1].id);
    assert_ne!(after.identities[0].id, after.identities[1].id);
}
