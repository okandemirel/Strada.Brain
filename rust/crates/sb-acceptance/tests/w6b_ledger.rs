//! `src/campaign/requirement-ledger.test.ts`. Every document is invented.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_acceptance::campaign::requirement_identity::{
    RequirementIdentity, decode_requirement, encode_requirement,
};
use sb_acceptance::campaign::requirement_ledger::*;
use sb_acceptance::campaign::requirement_rows::{ApprovedDocument, CompleteText, OwnerCandidate};
use sb_acceptance::campaign::scope_types::*;
use sb_contracts::AppError;
use sb_js::JsString;

const DOC: &str = concat!(
    "# Tide Keeper — Design\n",
    "\n",
    "## 1. World\n",
    "The lighthouse keeper lives on a rock between two harbours at the edge of the map.\n",
    "\n",
    "## 2. Rules\n",
    "TK-1: The keeper must refill the lamp before the tide turns.\n",
    "TK-2: A full lamp must burn for 90 seconds.\n",
    "TK-3: At most 3 ships may wait at the rock.\n",
    "\n",
    "## 3. Extras\n",
    "The fog horn must sound when a ship is within 2 tiles.\n",
);

const QUOTE: &str =
    "The lighthouse keeper lives on a rock between two harbours at the edge of the map.";
const TK1: &str = "TK-1: The keeper must refill the lamp before the tide turns.";
const TK2: &str = "TK-2: A full lamp must burn for 90 seconds.";

fn candidates(plan: [(&str, &str); 2]) -> Vec<OwnerCandidate> {
    plan.iter()
        .map(|(id, section)| OwnerCandidate {
            id: (*id).to_owned(),
            covered_sections: Some(vec![JsString::from(*section)]),
            prompt: None,
        })
        .collect()
}

fn ladder() -> Vec<OwnerCandidate> {
    candidates([("m1", "Rules"), ("m2", "Extras")])
}

fn swapped() -> Vec<OwnerCandidate> {
    candidates([("m1", "Extras"), ("m2", "Rules")])
}

fn options(at_ms: f64, excluded: &[&str]) -> LedgerReadOptions {
    LedgerReadOptions {
        at_ms,
        max_rows: None,
        excluded: excluded.iter().map(|x| JsString::from(*x)).collect(),
    }
}

fn build(text: &str, read: &LedgerReadOptions) -> RequirementLedger {
    let text = JsString::from(text);
    let sha = "1".repeat(64);
    build_ledger(
        ApprovedDocument {
            gdd_text: Some(&text),
            gdd_sha256: Some(&sha),
            gdd_revision: Some(1.0),
        },
        &ladder(),
        read,
        &[],
    )
    .unwrap()
    .expect("no ledger")
    .ledger
}

fn ledger_of(text: &str) -> RequirementLedger {
    build(text, &options(1_000.0, &[]))
}

fn labelled<'a>(rows: &'a [RequirementRow], label: &str) -> &'a RequirementRow {
    rows.iter()
        .find(|r| {
            r.label
                .as_ref()
                .is_some_and(|l| l.to_string_lossy() == label)
        })
        .unwrap_or_else(|| panic!("no {label}"))
}

fn starting<'a>(rows: &'a [RequirementRow], text: &str) -> &'a RequirementRow {
    rows.iter()
        .find(|r| r.text.to_string_lossy().starts_with(text))
        .unwrap()
}

fn waive(ledger: &mut RequirementLedger, label: &str) {
    let rid = labelled(&ledger.rows, label).rid.clone();
    let row = ledger.rows.iter_mut().find(|r| r.rid == rid).unwrap();
    row.status = RequirementStatus::Waived;
    row.waiver = Some(RowWaiver {
        user_id: "owner".to_owned(),
        at_ms: 5.0,
        reason: "deferred".into(),
    });
}

fn reason(row: &RequirementRow) -> Option<String> {
    row.waiver.as_ref().map(|w| w.reason.to_string_lossy())
}

fn labels(rows: &[RequirementRow]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            r.label
                .as_ref()
                .map_or_else(String::new, JsString::to_string_lossy)
        })
        .collect()
}

fn reread(
    ledger: &RequirementLedger,
    text: &str,
    sha: char,
    plan: &[OwnerCandidate],
    read: &LedgerReadOptions,
) -> LedgerAmendment {
    let gdd = GddRef {
        gdd_sha256: sha.to_string().repeat(64),
        gdd_revision: 2.0,
    };
    reread_ledger(ledger, &JsString::from(text), &gdd, plan, read).unwrap()
}

fn model(ledger: RequirementLedger, text: &str, reply: Option<String>) -> ModelPass {
    let ask: CompleteText = Rc::new(move |_: &str, _: JsString| {
        let reply = reply.clone();
        Box::pin(async move {
            reply
                .map(JsString::from)
                .ok_or_else(|| AppError::new("provider down"))
        })
    });
    let text = JsString::from(text);
    let pass = sb_rt::run(async move {
        Rc::new(
            sb_rt::start(complete_ledger_by_model(
                ledger,
                text,
                ask,
                ladder(),
                options(1_000.0, &[]),
            ))
            .await,
        )
    })
    .unwrap();
    Rc::try_unwrap(pass).ok().unwrap().unwrap()
}

fn model_row() -> Option<String> {
    Some(format!(
        r#"{{"rows":[{{"requirement":"the keeper lives on a rock between two harbours","quote":"{QUOTE}"}}]}}"#
    ))
}

fn night_watch() -> String {
    DOC.replace(
        "## 3. Extras",
        "### 2.1 Night Watch\nTK-7: The keeper must light the fog lamp at dusk.\nTK-8: The fog lamp must stay lit for 40 seconds.\n\n## 3. Extras",
    )
}

// ---- rereadLedger ----------------------------------------------------------------------------------

#[test]
fn drops_a_changed_waiver_keeps_a_cosmetic_one_and_retires_the_lost() {
    let mut ledger = ledger_of(DOC);
    waive(&mut ledger, "TK-1");
    waive(&mut ledger, "TK-2");
    let amended = DOC
        .replace(
            TK1,
            "TK-1: the keeper MUST refill the lamp, before the tide turns",
        )
        .replace(TK2, "TK-2: A full lamp must burn for 120 seconds.")
        .replace("TK-3: At most 3 ships may wait at the rock.\n", "");
    let result = reread(&ledger, &amended, 'b', &ladder(), &options(2_000.0, &[]));
    let tk1 = labelled(&result.ledger.rows, "TK-1");
    assert_eq!(tk1.status, RequirementStatus::Waived);
    assert_eq!(reason(tk1).as_deref(), Some("deferred"));
    assert_eq!(tk1.owner.as_deref(), Some("m1"));
    let tk2 = labelled(&result.ledger.rows, "TK-2");
    assert_eq!(tk2.status, RequirementStatus::Open);
    assert!(tk2.waiver.is_none());
    assert_eq!(labels(&result.waivers_dropped), ["TK-2"]);
    assert_eq!(labels(&result.retired), ["TK-3"]);
    assert!(!labels(&result.ledger.rows).contains(&"TK-3".to_owned()));
    assert_eq!(result.cosmetic, 1);
    assert_eq!(labels(&result.reopened), ["TK-2"]);
}

#[test]
fn a_changed_excluded_row_is_not_reopened() {
    let read = options(1_000.0, &["Rules: after launch"]);
    let ledger = build(DOC, &read);
    assert_eq!(
        labelled(&ledger.rows, "TK-2").status,
        RequirementStatus::Excluded
    );
    let amended = DOC
        .replace(TK2, "TK-2: A full lamp must burn for 120 seconds.")
        .replace(
            "The fog horn must sound when a ship is within 2 tiles.",
            "The fog horn must sound when a ship is within 4 tiles.",
        );
    let read = options(2_000.0, &["Rules: after launch"]);
    let result = reread(&ledger, &amended, 'd', &ladder(), &read);
    let tk2 = labelled(&result.ledger.rows, "TK-2");
    assert_eq!(
        tk2.text.to_string_lossy(),
        "TK-2: A full lamp must burn for 120 seconds."
    );
    assert_eq!(tk2.status, RequirementStatus::Excluded);
    assert!(!result.reopened.iter().any(|r| r.rid == tk2.rid));
    assert!(
        !describe_amendment(&result)
            .to_string_lossy()
            .contains("TK-2")
    );
    let horn = starting(&result.ledger.rows, "The fog horn");
    assert_eq!(result.reopened, std::slice::from_ref(horn));
    assert_eq!(horn.status, RequirementStatus::Open);
    assert_eq!(horn.owner.as_deref(), Some("m2"));
}

#[test]
fn keeps_a_model_row_still_quoted_and_owes_the_pass_again() {
    let first = model(ledger_of(DOC), DOC, model_row());
    assert_eq!(first.ledger.llm_added, 1.0);
    assert!(!model_pass_owed(&first.ledger));
    let amended = DOC.replace(TK2, "TK-2: A full lamp must burn for 75 seconds.");
    let result = reread(
        &first.ledger,
        &amended,
        'c',
        &ladder(),
        &options(2_000.0, &[]),
    );
    let kept = result
        .ledger
        .rows
        .iter()
        .find(|r| r.source == RequirementSource::LlmAdded)
        .unwrap();
    assert_eq!(kept.text.to_string_lossy(), QUOTE);
    assert_eq!(kept.gdd_revision, 2.0);
    let identity = decode_requirement(kept.encoded.clone()).unwrap().identity;
    assert_eq!(identity.unwrap().gdd_revision, Some(2.0));
    assert_eq!(
        sb_js::slice16(&amended, kept.span.start as i64, Some(kept.span.end as i64)),
        QUOTE
    );
    assert_eq!(result.ledger.llm_added, 1.0);
    assert!(model_pass_owed(&result.ledger));
}

// ---- adoptInFlightIdentities -----------------------------------------------------------------------

#[test]
fn adopts_only_an_identity_with_the_same_content() {
    let rows = ledger_of(DOC).rows;
    let tk1 = labelled(&rows, "TK-1").clone();
    let tk3 = labelled(&rows, "TK-3").clone();
    let encoded = |id: &str, text: &str, lineage: &str| {
        encode_requirement(&RequirementIdentity {
            id: id.to_owned(),
            text: text.into(),
            lineage: lineage.to_owned(),
            gdd_sha256: None,
            gdd_revision: None,
            supersedes: None,
            evidence_carried: None,
            carried_at_revision: None,
            reopened: None,
        })
        .unwrap()
    };
    let same_content = encoded(
        "req-777-aaaaaaaaaaaa",
        "tk-1: the keeper must refill the lamp before the tide turns",
        "req-700-bbbbbbbbbbbb",
    );
    let same_subject = encoded(
        "req-778-cccccccccccc",
        "TK-3: absent",
        "req-778-cccccccccccc",
    );
    let gdd = GddRef {
        gdd_sha256: "a".repeat(64),
        gdd_revision: 1.0,
    };
    let out =
        adopt_in_flight_identities(&rows, &[same_content, same_subject, TK2.into()], &gdd).unwrap();
    assert_eq!(out.adopted, 1);
    let adopted = labelled(&out.rows, "TK-1");
    assert_eq!(adopted.rid, "req-777-aaaaaaaaaaaa");
    assert_eq!(adopted.text, tk1.text);
    let identity = decode_requirement(adopted.encoded.clone())
        .unwrap()
        .identity
        .unwrap();
    assert_eq!(identity.lineage, "req-700-bbbbbbbbbbbb");
    assert_eq!(identity.gdd_revision, Some(1.0));
    assert_eq!(labelled(&out.rows, "TK-3").rid, tk3.rid);
    assert_eq!(labelled(&out.rows, "TK-2").rid, labelled(&rows, "TK-2").rid);
}

// ---- reownLedger -----------------------------------------------------------------------------------

fn owners_of(row: &RequirementRow) -> Vec<&str> {
    row.ownership
        .iter()
        .map(|o| o.milestone_id.as_str())
        .collect()
}

#[test]
fn a_new_ladder_owns_the_rows_again() {
    let mut ledger = build(DOC, &options(1_000.0, &["Extras: post-launch"]));
    assert_eq!(
        starting(&ledger.rows, "The fog horn").status,
        RequirementStatus::Excluded
    );
    let rid = labelled(&ledger.rows, "TK-1").rid.clone();
    let tk1 = ledger.rows.iter_mut().find(|r| r.rid == rid).unwrap();
    tk1.status = RequirementStatus::Passing;
    tk1.last = Some(RowResult {
        revision: "r".to_owned(),
        run_id: None,
        at_ms: 3.0,
        outcome: RowOutcome::Pass,
        detail: "ok".into(),
        compiled_before: None,
        check_sha: None,
        passed_with: None,
    });
    let replanned = reown_ledger(&ledger, &swapped(), &options(4_000.0, &[])).unwrap();
    let tk1 = labelled(&replanned.rows, "TK-1");
    assert_eq!(tk1.owner.as_deref(), Some("m2"));
    assert_eq!(tk1.status, RequirementStatus::Passing);
    assert_eq!(tk1.last.as_ref().unwrap().outcome, RowOutcome::Pass);
    assert_eq!(owners_of(tk1), ["m1", "m2"]);
    let lifted = starting(&replanned.rows, "The fog horn");
    assert_eq!(lifted.owner.as_deref(), Some("m1"));
    assert_eq!(lifted.status, RequirementStatus::Open);
    assert!(lifted.excluded_because.is_none());
}

#[test]
fn a_waived_row_keeps_its_waiver_and_an_owner() {
    let mut ledger = ledger_of(DOC);
    waive(&mut ledger, "TK-1");
    assert_eq!(labelled(&ledger.rows, "TK-1").owner.as_deref(), Some("m1"));
    let same = reown_ledger(&ledger, &ladder(), &options(4_000.0, &[])).unwrap();
    let tk1 = labelled(&same.rows, "TK-1");
    assert_eq!(tk1.status, RequirementStatus::Waived);
    assert_eq!(tk1.owner.as_deref(), Some("m1"));
    assert_eq!(reason(tk1).as_deref(), Some("deferred"));
    let moved = reown_ledger(&ledger, &swapped(), &options(4_000.0, &[])).unwrap();
    let waived = labelled(&moved.rows, "TK-1");
    assert_eq!(waived.status, RequirementStatus::Waived);
    assert_eq!(waived.owner.as_deref(), Some("m2"));
    assert_eq!(reason(waived).as_deref(), Some("deferred"));
    assert_eq!(owners_of(waived), ["m1", "m2"]);
    let amended = DOC.replace(
        TK1,
        "TK-1: The keeper must refill the lamp twice before the tide turns.",
    );
    let previous = RequirementLedger {
        rows: moved.rows.clone(),
        ..ledger
    };
    let result = reread(&previous, &amended, 'e', &swapped(), &options(5_000.0, &[]));
    let tk1 = labelled(&result.ledger.rows, "TK-1");
    assert_eq!(tk1.status, RequirementStatus::Open);
    assert_eq!(tk1.owner.as_deref(), Some("m2"));
}

#[test]
fn a_waived_row_under_an_excluded_heading_has_no_owner() {
    let watch = night_watch();
    let mut ledger = ledger_of(&watch);
    assert_eq!(labelled(&ledger.rows, "TK-7").owner.as_deref(), Some("m1"));
    waive(&mut ledger, "TK-7");
    let replan = options(4_000.0, &["Night Watch: after launch"]);
    let replanned = reown_ledger(&ledger, &ladder(), &replan).unwrap();
    let tk7 = labelled(&replanned.rows, "TK-7");
    assert_eq!(tk7.status, RequirementStatus::Waived);
    assert_eq!(reason(tk7).as_deref(), Some("deferred"));
    assert_eq!(tk7.owner, None);
    assert_eq!(
        labelled(&replanned.rows, "TK-8").status,
        RequirementStatus::Excluded
    );
    let amended = watch.replace(
        "TK-7: The keeper must light the fog lamp at dusk.",
        "TK-7: The keeper must light the fog lamp an hour before dusk.",
    );
    let previous = RequirementLedger {
        rows: replanned.rows.clone(),
        ..ledger
    };
    let read = options(5_000.0, &["Night Watch: after launch"]);
    let result = reread(&previous, &amended, '9', &ladder(), &read);
    let lifted = labelled(&result.ledger.rows, "TK-7");
    assert_eq!(lifted.status, RequirementStatus::Excluded);
    assert_eq!(lifted.owner, None);
    assert_eq!(
        labelled(&result.ledger.rows, "TK-8").status,
        RequirementStatus::Excluded
    );
}

#[test]
fn the_amendments_counts_add_up() {
    let watch = night_watch();
    let mut first = model(ledger_of(&watch), &watch, model_row()).ledger;
    waive(&mut first, "TK-2");
    waive(&mut first, "TK-7");
    let replan = options(4_000.0, &["Night Watch: after launch"]);
    let replanned = reown_ledger(&first, &ladder(), &replan).unwrap();
    let amended = watch
        .replace(
            TK1,
            "TK-1: the keeper MUST refill the lamp, before the tide turns",
        )
        .replace(TK2, "TK-2: A full lamp must burn for 120 seconds.")
        .replace(
            "TK-3: At most 3 ships may wait at the rock.\n",
            "TK-4: A ship must signal twice before it docks.\n",
        )
        .replace(
            "TK-7: The keeper must light the fog lamp at dusk.",
            "TK-7: The keeper must light the fog lamp an hour before dusk.",
        );
    let read = options(5_000.0, &["Night Watch: after launch"]);
    let result = reread(&replanned, &amended, '8', &ladder(), &read);
    assert_eq!(
        labelled(&result.ledger.rows, "TK-7").status,
        RequirementStatus::Excluded
    );
    assert_eq!(labels(&result.reopened), ["TK-2"]);
    assert_eq!(labels(&result.retired), ["TK-3"]);
    assert_eq!(labels(&result.waivers_dropped), ["TK-2"]);
    let told = describe_amendment(&result).to_string_lossy();
    assert!(!told.contains("TK-7"));
    let counted = result.unchanged
        + result.cosmetic
        + result.reopened.len()
        + result.changed_excluded
        + result.added
        + result.kept;
    assert_eq!(counted, result.ledger.rows.len());
    assert_eq!(
        (
            result.cosmetic,
            result.changed_excluded,
            result.added,
            result.kept
        ),
        (1, 1, 1, 1)
    );
    assert!(told.contains("1 changed but still excluded by the plan"));
    assert!(told.contains("1 added earlier by the model or a review, still quoted"));
}

#[test]
fn a_waived_row_that_moved_is_owned_by_its_new_section() {
    let mut ledger = ledger_of(DOC);
    waive(&mut ledger, "TK-1");
    let moved = DOC.replace(&format!("{TK1}\n"), "").replace(
        "## 3. Extras\n",
        "## 3. Extras\nTK-1: the keeper must refill the lamp, before the tide turns\n",
    );
    let result = reread(&ledger, &moved, 'f', &ladder(), &options(2_000.0, &[]));
    let row = labelled(&result.ledger.rows, "TK-1");
    assert!(row.section.to_string_lossy().contains("Extras"));
    assert_eq!(row.status, RequirementStatus::Waived);
    assert_eq!(reason(row).as_deref(), Some("deferred"));
    assert_eq!(row.owner.as_deref(), Some("m2"));
}

// ---- completeLedgerByModel -------------------------------------------------------------------------

#[test]
fn a_pass_whose_calls_all_failed_stays_owed() {
    let ledger = ledger_of(DOC);
    let pass = model(ledger.clone(), DOC, None);
    assert!(!pass.ran);
    assert_eq!(pass.ledger, ledger);
    assert!(model_pass_owed(&pass.ledger));
}
