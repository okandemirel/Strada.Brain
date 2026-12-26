//! `src/campaign/review-findings.test.ts`. The GDD wording is invented.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use sb_acceptance::campaign::model::GateMode;
use sb_acceptance::campaign::requirement_identity::{RequirementIdentity, encode_requirement};
use sb_acceptance::campaign::review_findings::*;
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::closes_by_ledger;
use sb_js::JsString;
use sha2::{Digest, Sha256};

const AT: f64 = 1_000_000.0;
const PP1: &str =
    "PP-01 A pelican gains one metre of height for every second spent inside an updraft.";
const PP2: &str =
    "PP-02 A letter is delivered only when the pelican lands on the roof that matches its stamp.";
const WIND: &str = "The wind indicator must show the current gust direction";

fn rev() -> String {
    "9".repeat(40)
}

fn town(i: usize) -> String {
    format!("Town {i} must have its own post office with a distinct roof colour.")
}

fn gdd() -> String {
    let mut lines: Vec<String> = [
        "# Pelican Post",
        "## Glossary",
        "Updraft — a column of rising air that lifts any pelican flying through it.",
        "## 3 Flight",
        PP1,
        PP2,
        WIND,
        "at all times during a delivery.",
        "## 7 Business",
        "Day-7 retention rate must reach at least 20 percent within the first month.",
        "## 8 Towns",
    ]
    .iter()
    .map(|x| (*x).to_owned())
    .collect();
    lines.extend((1..=12).map(town));
    lines.join("\n")
}

fn sha() -> String {
    Sha256::digest(gdd().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn test_ref(name: &str, path: &str, body_sha: &str) -> AcceptanceCheckRef {
    AcceptanceCheckRef::Test {
        test_name: name.to_owned(),
        path: path.to_owned(),
        body_sha: body_sha.to_owned(),
        constructs: None,
        superseded_at_ms: None,
        weak: None,
    }
}

fn retired(check: &AcceptanceCheckRef, why: &str) -> AcceptanceCheckRef {
    let mut out = check.clone();
    if let AcceptanceCheckRef::Test {
        superseded_at_ms,
        weak,
        ..
    } = &mut out
    {
        *superseded_at_ms = Some(AT);
        *weak = Some(why.into());
    }
    out
}

fn result(outcome: RowOutcome, at_ms: f64, detail: &str) -> RowResult {
    RowResult {
        revision: rev(),
        run_id: None,
        at_ms,
        outcome,
        detail: detail.into(),
        compiled_before: None,
        check_sha: None,
        passed_with: None,
    }
}

fn row(rid: &str, label: Option<&str>, text: &str) -> RequirementRow {
    let gdd = gdd();
    let at = gdd.find(text).unwrap();
    let before = gdd.split_at(at).0;
    let start = sb_js::len16(before);
    RequirementRow {
        rid: rid.to_owned(),
        encoded: encode_requirement(&RequirementIdentity {
            id: rid.to_owned(),
            text: text.into(),
            lineage: rid.to_owned(),
            gdd_sha256: Some(sha()),
            gdd_revision: Some(1.0),
            supersedes: None,
            evidence_carried: None,
            carried_at_revision: None,
            reopened: None,
        })
        .unwrap(),
        label: label.map(JsString::from),
        text: text.into(),
        section: "3 Flight".into(),
        section_path: Some(vec!["3 Flight".into()]),
        section_number: Some("3".into()),
        line: before.split('\n').count() as f64,
        span: RowSpan {
            start: start as f64,
            end: (start + sb_js::len16(text)) as f64,
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: Some("m1".to_owned()),
        ownership: vec![RowOwnership {
            milestone_id: "m1".to_owned(),
            reason: OwnershipReason::CoveredSection,
            detail: None,
            at_ms: 1.0,
        }],
        status: RequirementStatus::Passing,
        excluded_because: None,
        waiver: None,
        checks: vec![test_ref(
            &format!("Strada.Acceptance.M1.Acceptance_M1.R_{rid}"),
            "Assets/StradaAcceptance/Acceptance_M1.cs",
            &"a".repeat(64),
        )],
        last: Some(result(RowOutcome::Pass, 5.0, "passed in run r1")),
        gdd_sha256: sha(),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

fn two() -> Vec<RequirementRow> {
    vec![
        row("req-1-k1", Some("PP-01"), PP1),
        row("req-2-k2", Some("PP-02"), PP2),
    ]
}

fn ledger(rows: Vec<RequirementRow>) -> RequirementLedger {
    RequirementLedger {
        version: 1.0,
        gdd_sha256: sha(),
        gdd_revision: 1.0,
        extracted_at_ms: 1.0,
        rows,
        overflow: RequirementOverflow {
            count: 0.0,
            sections: vec![],
        },
        numbering_gaps: vec![],
        llm_added: 0.0,
        model_pass_revision: None,
    }
}

fn weak(named: &[(&str, &str)]) -> ReviewFindings {
    ReviewFindings {
        found: true,
        weak_checks: named
            .iter()
            .map(|(rid, why)| ReviewWeakCheck {
                rid: (*rid).into(),
                why: (*why).into(),
            })
            .collect(),
        missing: vec![],
        unreadable: vec![],
    }
}

fn missing(quotes: &[(&str, &str)]) -> ReviewFindings {
    ReviewFindings {
        missing: quotes
            .iter()
            .map(|(quote, why)| ReviewMissing {
                gdd_quote: (*quote).into(),
                why: (*why).into(),
            })
            .collect(),
        ..weak(&[])
    }
}

fn apply_to(l: &RequirementLedger, f: &ReviewFindings, text: &str) -> ReviewApplication {
    let text = JsString::from(text);
    apply_review_findings(
        l,
        f,
        ApplyOptions {
            gdd_text: Some(&text),
            at_ms: AT,
        },
    )
    .unwrap()
}

fn apply(l: &RequirementLedger, f: &ReviewFindings) -> ReviewApplication {
    apply_to(l, f, &gdd())
}

fn parse(text: &str) -> ReviewFindings {
    parse_review_findings(Some(&JsString::from(text))).unwrap()
}

fn text(x: &JsString) -> String {
    x.to_string_lossy()
}

fn said(x: &ReviewApplication) -> String {
    x.disclosed.iter().map(text).collect::<Vec<_>>().join("\n")
}

fn rids(rows: &[RequirementRow]) -> Vec<&str> {
    rows.iter().map(|r| r.rid.as_str()).collect()
}

fn reopened_record(applied: &ReviewApplication) -> Vec<String> {
    review_gate_record(applied, GateMode::On)
        .reopened
        .iter()
        .map(text)
        .collect()
}

type Pairs = Vec<(String, String)>;

fn pairs(f: &ReviewFindings) -> (Pairs, Pairs) {
    (
        f.weak_checks
            .iter()
            .map(|c| (text(&c.rid), text(&c.why)))
            .collect(),
        f.missing
            .iter()
            .map(|c| (text(&c.gdd_quote), text(&c.why)))
            .collect(),
    )
}

fn owned(a: &str, b: &str) -> (String, String) {
    (a.to_owned(), b.to_owned())
}

// ---- parseReviewFindings ---------------------------------------------------------------------------

#[test]
fn reads_the_tail_after_prose() {
    let parsed = parse(
        &[
            "VERDICT: NOT DELIVERABLE",
            r#"BLOCKERS: 1. the "wind indicator is missing {see HUD.cs}"#,
            r#"{"weakChecks":[{"rid":"req-2-k2","why":"asserts true"}],"missing":[{"gddQuote":"The wind indicator must show the current gust direction","why":"no HUD"}]}"#,
        ]
        .join("\n"),
    );
    assert!(parsed.found && parsed.unreadable.is_empty());
    assert_eq!(
        pairs(&parsed),
        (
            vec![owned("req-2-k2", "asserts true")],
            vec![owned(WIND, "no HUD")]
        )
    );
}

#[test]
fn the_last_findings_object_wins() {
    let quote = "x".repeat(30);
    let tail = format!(
        "{{\n  \"weakChecks\": [],\n  \"missing\": [\n    {{\n      \"gddQuote\": \"{quote}\",\n      \"why\": \"y\"\n    }}\n  ]\n}}"
    );
    let parsed = parse(
        &[
            r#"For example {"weakChecks":[{"rid":"req-0-example","why":"example"}]} would name a row."#,
            "```json",
            &tail,
            "```",
        ]
        .join("\n"),
    );
    assert_eq!(pairs(&parsed), (vec![], vec![owned(&quote, "y")]));
}

#[test]
fn no_tail_is_not_found_and_odd_entries_are_unreadable() {
    let none = parse("VERDICT: DELIVERABLE\nBLOCKERS: none");
    assert!(!none.found && none.unreadable.is_empty());
    assert_eq!(pairs(&none), (vec![], vec![]));
    let parsed =
        parse(r#"{"weakChecks":[{"why":"no rid"},"req-1-k1"],"missing":[{"quote":"wrong key"}]}"#);
    assert!(parsed.found);
    assert_eq!(pairs(&parsed), (vec![], vec![]));
    assert_eq!(parsed.unreadable.len(), 3);
}

// ---- applyReviewFindings ---------------------------------------------------------------------------

#[test]
fn a_weak_check_retires_its_test_and_reopens_the_row() {
    let before = ledger(two());
    let snapshot = before.clone();
    let applied = apply(
        &before,
        &weak(&[("req-2-k2", "asserts true"), ("PP-02", "again, by label")]),
    );
    assert_eq!(before, snapshot);
    assert_eq!(rids(&applied.reopened), ["req-2-k2"]);
    assert!(said(&applied).contains("this review already retired it"));
    let open = applied
        .ledger
        .rows
        .iter()
        .find(|r| r.rid == "req-2-k2")
        .unwrap()
        .clone();
    assert_eq!(open.status, RequirementStatus::Open);
    assert!(open.last.is_none());
    assert_eq!(
        open.checks,
        [retired(&before.rows[1].checks[0], "asserts true")]
    );
    let restored = RequirementRow {
        last: before.rows[1].last.clone(),
        ..open.clone()
    };
    assert!(!closes_by_ledger(&restored, &rev()));
    let mut regenerated = open;
    regenerated.checks.push(test_ref(
        "Strada.Acceptance.M1.Acceptance_M1.R_req_2_k2_v2",
        "Assets/StradaAcceptance/Acceptance_M1.cs",
        &"b".repeat(64),
    ));
    assert!(!closes_by_ledger(&regenerated, &rev()));
    regenerated.status = RequirementStatus::Passing;
    regenerated.last = Some(result(RowOutcome::Pass, 9.0, "passed in run r2"));
    assert!(closes_by_ledger(&regenerated, &rev()));
    assert_eq!(applied.ledger.rows[0], before.rows[0]);
    assert_eq!(reopened_record(&applied), ["PP-02 (§3) — asserts true"]);
}

#[test]
fn a_weak_call_that_changes_nothing_is_disclosed() {
    let mut rows = two();
    rows[0].status = RequirementStatus::Waived;
    rows[0].waiver = Some(RowWaiver {
        user_id: "owner".to_owned(),
        at_ms: 1.0,
        reason: "cut from scope".into(),
    });
    rows[1].checks = vec![];
    rows[1].status = RequirementStatus::Open;
    rows[1].last = None;
    let applied = apply(
        &ledger(rows.clone()),
        &weak(&[("req-1-k1", "a"), ("req-2-k2", "b"), ("req-404", "c")]),
    );
    assert!(applied.reopened.is_empty());
    assert_eq!(applied.ledger.rows, rows);
    let said = said(&applied);
    assert!(said.contains("a person waived it"));
    assert!(said.contains("no current system test"));
    assert!(said.contains(r#""req-404": no GDD row has that id"#));
}

#[test]
fn a_label_names_a_row_only_when_one_carries_it() {
    let rows = vec![
        row("req-1-k1", Some("PP-01"), PP1),
        row("req-2-k2", Some("PP-01"), PP2),
    ];
    let applied = apply(&ledger(rows), &weak(&[("PP-01", "ambiguous")]));
    assert!(applied.reopened.is_empty());
    assert!(text(&applied.disclosed[0]).contains("no GDD row has that id"));
}

#[test]
fn a_verbatim_quote_becomes_a_review_row() {
    let quote =
        "The wind indicator must show the current gust direction at all times during a delivery.";
    let applied = apply(&ledger(two()), &missing(&[(quote, "no HUD")]));
    assert_eq!(applied.added.len(), 1);
    let added = &applied.added[0];
    assert_eq!(added.source, RequirementSource::ReviewAdded);
    assert_eq!(added.status, RequirementStatus::Open);
    assert_eq!(text(&added.text), quote);
    assert_eq!(text(&added.section), "Flight");
    assert_eq!(
        added.section_number.as_ref().map(text).as_deref(),
        Some("3")
    );
    assert!(added.checks.is_empty() && added.ownership.is_empty());
    assert_eq!((&added.gdd_sha256, added.gdd_revision), (&sha(), 1.0));
    assert!(added.owner.is_none());
    assert_eq!(
        rids(&applied.ledger.rows),
        ["req-1-k1", "req-2-k2", added.rid.as_str()]
    );
    let distinct: BTreeSet<_> = rids(&applied.ledger.rows).into_iter().collect();
    assert_eq!(distinct.len(), 3);
    let record = review_gate_record(&applied, GateMode::On);
    assert!(text(&record.added[0]).contains(WIND));
}

#[test]
fn what_is_not_a_new_rule_is_disclosed_only() {
    let applied = apply(
        &ledger(two()),
        &missing(&[
            (
                "the wind arrow should always point where the gust blows",
                "paraphrase",
            ),
            ("Updraft", "short"),
            (
                "A pelican gains one metre of height for every second spent inside an updraft.",
                "already a row",
            ),
            (
                "a column of rising air that lifts any pelican flying through it",
                "glossary",
            ),
            (
                "Day-7 retention rate must reach at least 20 percent within the first month.",
                "kpi",
            ),
        ]),
    );
    assert!(applied.added.is_empty());
    assert_eq!(applied.ledger, ledger(two()));
    let said = said(&applied);
    for part in [
        "not verbatim in the approved GDD",
        "quote too short",
        "duplicate of an existing row (req-1-k1)",
        "document apparatus",
        "never blocks",
    ] {
        assert!(said.contains(part), "{part}");
    }
}

#[test]
fn one_review_adds_at_most_the_cap() {
    let towns: Vec<String> = (1..=12).map(town).collect();
    let quotes: Vec<(&str, &str)> = towns.iter().map(|q| (q.as_str(), "absent")).collect();
    let applied = apply(&ledger(two()), &missing(&quotes));
    assert_eq!(applied.added.len(), REVIEW_MAX_ADDED_ROWS);
    let past = format!("past the {REVIEW_MAX_ADDED_ROWS} rows");
    let count = applied
        .disclosed
        .iter()
        .filter(|d| text(d).contains(&past))
        .count();
    assert_eq!(count, 2);
}

#[test]
fn a_quote_is_read_against_the_rows_text() {
    let storm = "A storm grounds every pelican for 30 seconds.";
    let amended = format!("{}\n{storm}", gdd());
    let applied = apply_to(&ledger(two()), &missing(&[(storm, "x")]), &amended);
    assert!(applied.added.is_empty());
    assert!(text(&applied.disclosed[0]).contains("another text than the approved GDD"));
}

#[test]
fn never_closes() {
    let mut rows = vec![row("req-1-k1", Some("PP-01"), PP1)];
    rows[0].status = RequirementStatus::Failing;
    rows[0].last = Some(result(RowOutcome::Fail, 5.0, "was 0"));
    let failing = ledger(rows);
    let none = apply(
        &failing,
        &ReviewFindings {
            found: false,
            ..weak(&[])
        },
    );
    assert_eq!(none.ledger, failing);
    assert_eq!(
        said(&none),
        "the review ended with no findings object, so it reopened and added nothing"
    );
    let weak = apply(&failing, &weak(&[("req-1-k1", "x")]));
    assert_eq!(weak.ledger.rows[0].status, RequirementStatus::Failing);
    assert!(!closes_by_ledger(&weak.ledger.rows[0], &rev()));
}

#[test]
fn only_a_pass_rests_on_the_weak_check() {
    let mut rows = vec![
        row("req-1-k1", Some("PP-01"), PP1),
        row("req-2-k2", Some("PP-02"), PP2),
        row("req-3-k3", None, WIND),
    ];
    let states = [
        (
            RequirementStatus::Failing,
            result(RowOutcome::Fail, 5.0, "Expected 1 metre but was 0"),
        ),
        (
            RequirementStatus::CheckFault,
            result(
                RowOutcome::CheckFault,
                5.0,
                "the test could not find the pelican",
            ),
        ),
        (
            RequirementStatus::Unmeasured,
            result(RowOutcome::Unmeasured, 5.0, "no editor could run it"),
        ),
    ];
    for (row, (status, last)) in rows.iter_mut().zip(states) {
        row.status = status;
        row.last = Some(last);
    }
    let named: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r.rid.as_str(), "asserts true"))
        .collect();
    let applied = apply(&ledger(rows.clone()), &weak(&named));
    for (before, after) in rows.iter().zip(&applied.ledger.rows) {
        assert_eq!(after.status, before.status);
        assert_eq!(after.last, before.last);
        assert_eq!(after.checks, [retired(&before.checks[0], "asserts true")]);
        assert!(!closes_by_ledger(after, &rev()));
    }
    assert_eq!(rids(&applied.reopened), rids(&rows));
    let record = reopened_record(&applied);
    assert_eq!(record.len(), 3);
    assert_eq!(record[0], "PP-01 (§3) (stays failing) — asserts true");
    assert_eq!(record[1], "PP-02 (§3) (stays check-fault) — asserts true");
    assert!(record[2].ends_with("(stays unmeasured) — asserts true"));
}

#[test]
fn one_review_reopens_at_most_the_cap() {
    let towns: Vec<RequirementRow> = (1..=12)
        .map(|i| row(&format!("req-t{i}"), None, &town(i)))
        .collect();
    let named: Vec<(&str, &str)> = towns
        .iter()
        .map(|r| (r.rid.as_str(), "reads a constant"))
        .collect();
    let applied = apply(&ledger(towns.clone()), &weak(&named));
    let cap = 10;
    assert_eq!(applied.reopened.len(), cap);
    let past = format!("past the {cap} rows one review may reopen");
    let count = applied
        .disclosed
        .iter()
        .filter(|d| text(d).contains(&past))
        .count();
    assert_eq!(count, 12 - cap);
    assert_eq!(applied.ledger.rows[cap..], towns[cap..]);
    assert_eq!(REVIEW_MAX_REOPENED_ROWS, cap);
}

// ---- reviewRowsOf ----------------------------------------------------------------------------------

#[test]
fn lists_the_rows_that_can_block() {
    let mut rows = vec![
        row("req-1-k1", Some("PP-01"), PP1),
        row("req-2-k2", None, PP2),
        row(
            "req-3-k3",
            None,
            "Day-7 retention rate must reach at least 20 percent within the first month.",
        ),
    ];
    let mut old = test_ref("Old", "p", "c");
    if let AcceptanceCheckRef::Test {
        superseded_at_ms, ..
    } = &mut old
    {
        *superseded_at_ms = Some(3.0);
    }
    rows[0].checks = vec![old, test_ref("New", "p", "d")];
    rows[1].checks = vec![];
    rows[1].section_number = None;
    rows[2].kind = RequirementKind::Aspiration;
    rows[2].status = RequirementStatus::Excluded;
    let listed: Vec<_> = review_rows_of(&ledger(rows))
        .iter()
        .map(|r| {
            (
                text(&r.rid),
                r.label.as_ref().map(text),
                text(&r.r#where),
                text(&r.text),
                r.test.as_ref().map(text),
            )
        })
        .collect();
    let s = |x: &str| x.to_owned();
    assert_eq!(
        listed,
        [
            (
                s("req-1-k1"),
                Some(s("PP-01")),
                s("§3"),
                s(PP1),
                Some(s("New"))
            ),
            (s("req-2-k2"), None, s("3 Flight"), s(PP2), None),
        ]
    );
}
