//! `src/campaign/judged-rows-rule.test.ts`: the rows a worker is shown are the rows the judge
//! lets decide.
//!
//! The original swaps the judge's predicate under the block and the report. Nothing swaps it
//! here: the block and the report are held to the judge's own answer for every kind and status
//! instead.

#![allow(clippy::unwrap_used)]

mod w6b;

use sb_acceptance::campaign::acceptance_prompt::rows_judged_for;
use sb_acceptance::campaign::scope_report::row_blocks;
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::row_decides;
use sb_js::json;

fn row(rid: &str) -> RequirementRow {
    RequirementRow {
        rid: rid.to_owned(),
        encoded: rid.into(),
        label: None,
        text: format!("Row {rid} of the quay rules.").into(),
        section: "12.5 Quay rules".into(),
        section_path: None,
        section_number: None,
        line: 1.0,
        span: RowSpan {
            start: 0.0,
            end: 1.0,
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: Some("m1".to_owned()),
        ownership: vec![],
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: vec![],
        last: None,
        gdd_sha256: "a".repeat(64),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

#[test]
fn the_judge_keeps_what_cannot_decide_out() {
    assert!(row_decides(&row("open")));
    for kind in [RequirementKind::Aspiration, RequirementKind::Judgement] {
        assert!(!row_decides(&RequirementRow {
            kind,
            ..row("kind")
        }));
    }
    for status in [RequirementStatus::Waived, RequirementStatus::Excluded] {
        assert!(!row_decides(&RequirementRow {
            status,
            ..row("status")
        }));
    }
}

#[test]
fn the_block_and_the_report_follow_the_judges_rule() {
    let kinds = [
        "rule",
        "constant",
        "range",
        "input",
        "flow",
        "screen",
        "claim",
        "aspiration",
        "judgement",
    ];
    let statuses = [
        "open",
        "passing",
        "failing",
        "check-fault",
        "unmeasured",
        "excluded",
        "waived",
    ];
    let mut rows = Vec::new();
    for kind in kinds {
        for status in statuses {
            let mut r = row(&format!("req-{kind}-{status}"));
            r.kind = RequirementKind::parse(kind).unwrap();
            r.status = RequirementStatus::parse(status).unwrap();
            rows.push(r);
        }
    }
    let ledger = RequirementLedger {
        version: 1.0,
        gdd_sha256: "a".repeat(64),
        gdd_revision: 1.0,
        extracted_at_ms: 1.0,
        rows: rows.clone(),
        overflow: RequirementOverflow {
            count: 0.0,
            sections: vec![],
        },
        numbering_gaps: vec![],
        llm_added: 0.0,
        model_pass_revision: None,
    };
    let milestone = w6b::milestone(&json::parse(r#"{"id":"m1"}"#).unwrap());
    let decided: Vec<_> = rows.iter().filter(|r| row_decides(r)).collect();
    let shown = rows_judged_for(&ledger, &milestone);
    let shown: Vec<_> = shown.iter().collect();
    assert_eq!(shown, decided);
    for r in &rows {
        assert_eq!(row_blocks(r), row_decides(r), "{}", r.rid);
    }
}
