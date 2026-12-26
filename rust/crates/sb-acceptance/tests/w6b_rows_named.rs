//! The `rowsNamedBy` cases of `src/campaign/campaign-scope-report.test.ts`: which rows the target of a
//! waiver names. The file's other cases ask `CampaignManager`.

#![allow(clippy::unwrap_used)]

mod w6b;

use sb_acceptance::campaign::scope_report::rows_named_by;
use sb_acceptance::campaign::scope_types::RequirementLedger;
use sb_js::JsString;
use sb_js::json;

/// A ledger of rows given as their id and one more field.
fn ledger(rows: &[(&str, &str, &str)]) -> RequirementLedger {
    let rows: Vec<String> = rows
        .iter()
        .map(|(rid, key, value)| {
            format!(
                r#"{{"rid":"{rid}","encoded":"{rid}","text":"t","section":"S","line":1,"span":{{"start":0,"end":1}},"kind":"rule","source":"extracted","ownership":[],"status":"open","checks":[],"gddSha256":"s","gddRevision":1,"{key}":"{value}"}}"#
            )
        })
        .collect();
    let text = format!(
        r#"{{"version":1,"gddSha256":"s","gddRevision":1,"extractedAtMs":1,"rows":[{}],"overflow":{{"count":0,"sections":[]}},"numberingGaps":[],"llmAdded":0}}"#,
        rows.join(",")
    );
    w6b::ledger(&json::parse(&text).unwrap())
}

fn named(ledger: &RequirementLedger, target: &str) -> (Vec<String>, String) {
    let (rows, how) = rows_named_by(ledger, &JsString::from(target)).unwrap();
    (
        rows.iter().map(|r| r.rid.clone()).collect(),
        how.to_string_lossy(),
    )
}

fn rids(ledger: &RequirementLedger, target: &str) -> Vec<String> {
    named(ledger, target).0
}

#[test]
fn reads_one_label_through_the_forms_a_person_writes_it_in() {
    let l = ledger(&[("R1", "label", "G-04"), ("R2", "label", "LD-1")]);
    for target in ["G-04", "g04", "G4", "g 4", "G_04", "G-004"] {
        let (rows, how) = named(&l, target);
        assert_eq!(rows, ["R1"], "{target}");
        assert_eq!(how, format!("label {target}"));
    }
}

#[test]
fn does_not_take_one_label_for_another_that_differs_only_in_a_digit() {
    let l = ledger(&[("R1", "label", "G-1"), ("R2", "label", "G-10")]);
    assert_eq!(rids(&l, "G1"), ["R1"]);
    assert_eq!(rids(&l, "G10"), ["R2"]);
}

#[test]
fn names_a_row_by_its_id_before_trying_it_as_a_label() {
    let l = ledger(&[("R7", "label", "G-2"), ("R8", "label", "R7")]);
    let (rows, how) = named(&l, "r7");
    assert_eq!(rows, ["R7"]);
    assert_eq!(how, "row R7");
}

#[test]
fn names_a_section_and_every_subsection_under_it_and_nothing_beside_it() {
    let l = ledger(&[
        ("R1", "sectionNumber", "7"),
        ("R2", "sectionNumber", "7.4"),
        ("R3", "sectionNumber", "7.4.1"),
        ("R4", "sectionNumber", "71"),
    ]);
    assert_eq!(rids(&l, "§7.4"), ["R2", "R3"]);
    assert_eq!(rids(&l, "§7"), ["R1", "R2", "R3"]);
    assert_eq!(named(&l, "§7.4").1, "section §7.4");
}

#[test]
fn waives_nothing_for_a_target_that_names_nothing_an_empty_one_included() {
    let l = ledger(&[("R1", "label", "G-04")]);
    for target in ["G-05", "   ", "§9"] {
        assert!(rids(&l, target).is_empty(), "{target}");
    }
}
