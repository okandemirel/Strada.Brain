//! `campaign/review-findings.ts`: the independent delivery review's findings, as data the scope
//! gate acts on. The review never closes, removes or reclassifies a row. Pure: the caller passes
//! the ledger, the approved text and the clock.

use sha2::{Digest, Sha256};

use sb_js::json::{Value, parse_js, stringify};
use sb_js::{JsError, JsString};
use sb_providers::agents::review::codex_second_opinion::ReviewRow;

use super::campaign_storage::codec::forget_key;
use super::model::GateMode;
use super::requirement_rows::{RowsFromQuotesOptions, rows_from_quotes};
use super::scope::{cat, clip, trimmed};
use super::scope_report::row_ref;
use super::scope_types::{
    AcceptanceCheckRef, RequirementKind, RequirementLedger, RequirementRow, RequirementSource,
    RequirementStatus,
};
use super::scope_verdict::row_decides;

/// One review may add at most this many rows.
pub const REVIEW_MAX_ADDED_ROWS: usize = 10;

/// One review may retire at most this many checks.
pub const REVIEW_MAX_REOPENED_ROWS: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewWeakCheck {
    pub rid: JsString,
    pub why: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewMissing {
    pub gdd_quote: JsString,
    pub why: JsString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewFindings {
    /// Whether the answer ended with a findings object at all.
    pub found: bool,
    pub weak_checks: Vec<ReviewWeakCheck>,
    pub missing: Vec<ReviewMissing>,
    /// Entries of neither shape, as the reviewer wrote them.
    pub unreadable: Vec<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewApplication {
    /// The ledger with the findings applied; the one passed in when nothing changed.
    pub ledger: RequirementLedger,
    pub reopened: Vec<RequirementRow>,
    pub added: Vec<RequirementRow>,
    /// Findings that changed nothing, each with why.
    pub disclosed: Vec<JsString>,
}

/// What the gate did with one review, for the delivery decision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewGateOutcome {
    pub reopened: Vec<String>,
    pub added: Vec<String>,
    pub disclosed: Vec<JsString>,
    /// reopened + added.
    pub changed: usize,
}

/// What the gate did, in a person's words.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewGateRecord {
    pub reopened: Vec<JsString>,
    pub added: Vec<JsString>,
    pub disclosed: Vec<JsString>,
    /// Shadow records what the findings would hold and decides nothing.
    pub mode: GateMode,
}

fn tail_start() -> crate::re::Pattern {
    re!(r#"\{\s*"(?:weakChecks|missing)"\s*:"#, "g")
}

fn entries(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(items)) => items.iter().collect(),
        None | Some(Value::Undefined) => Vec::new(),
        Some(other) => vec![other],
    }
}

/// The entry's `key`, where it is an object holding a string that says something.
fn worded<'a>(entry: &'a Value, key: &str) -> Option<&'a JsString> {
    entry
        .as_object()?
        .get(key)?
        .as_str()
        .filter(|s| !trimmed(s).is_empty())
}

fn why_of(entry: &Value) -> JsString {
    entry
        .get("why")
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default()
}

fn read_findings(parsed: &Value) -> Result<ReviewFindings, JsError> {
    let mut out = ReviewFindings {
        found: true,
        ..ReviewFindings::default()
    };
    for entry in entries(parsed.get("weakChecks")) {
        match worded(entry, "rid") {
            Some(rid) => out.weak_checks.push(ReviewWeakCheck {
                rid: trimmed(rid),
                why: why_of(entry),
            }),
            None => out.unreadable.push(cat!("weakChecks: ", stringify(entry)?)),
        }
    }
    for entry in entries(parsed.get("missing")) {
        match worded(entry, "gddQuote") {
            Some(quote) => out.missing.push(ReviewMissing {
                gdd_quote: quote.clone(),
                why: why_of(entry),
            }),
            None => out.unreadable.push(cat!("missing: ", stringify(entry)?)),
        }
    }
    Ok(out)
}

/// The findings tail of a review's answer: the LAST object that opens with `weakChecks` or
/// `missing`, fenced or not.
pub fn parse_review_findings(text: Option<&JsString>) -> Result<ReviewFindings, JsError> {
    let units = text.map(JsString::units).unwrap_or_default();
    let closing = [u16::from(b'}')];
    let starts: Vec<usize> = tail_start().all_u(units)?.iter().map(|m| m.index).collect();
    for &start in starts.iter().rev() {
        let mut end = sb_js::last_index_of_units(units, &closing, None);
        while let Some(at) = end.filter(|&at| at > start) {
            let slice = units.get(start..=at).unwrap_or_default();
            if let Ok(parsed) = parse_js(&JsString::from_units(slice.to_vec()))
                && parsed.as_object().is_some()
            {
                return read_findings(&parsed);
            }
            end = sb_js::last_index_of_units(units, &closing, Some(at - 1));
        }
    }
    Ok(ReviewFindings::default())
}

/// The rows a review prompt lists: the ones that can block, with their current system test.
pub fn review_rows_of(ledger: &RequirementLedger) -> Vec<ReviewRow> {
    ledger
        .rows
        .iter()
        .filter(|r| row_decides(r))
        .map(|row| ReviewRow {
            rid: row.rid.as_str().into(),
            label: row.label.clone(),
            r#where: match row.section_number.as_ref().filter(|n| !n.is_empty()) {
                Some(n) => cat!("§", n),
                None => row.section.clone(),
            },
            text: row.text.clone(),
            test: row.checks.iter().find_map(|c| match c {
                AcceptanceCheckRef::Test {
                    test_name,
                    superseded_at_ms: None,
                    ..
                } => Some(test_name.as_str().into()),
                _ => None,
            }),
        })
        .collect()
}

fn why_never_blocks(row: &RequirementRow) -> JsString {
    match row.status {
        RequirementStatus::Waived => "a person waived it".into(),
        RequirementStatus::Excluded => clip(
            &row.excluded_because
                .clone()
                .unwrap_or_else(|| "it is excluded".into()),
            120,
        ),
        _ if row.kind == RequirementKind::Aspiration => "an aspiration".into(),
        _ => "look and feel".into(),
    }
}

/// A label names a row only when exactly one row carries it.
fn row_index_of(rows: &[RequirementRow], named: &JsString) -> Option<usize> {
    if let Some(i) = rows
        .iter()
        .position(|r| named.units().iter().copied().eq(r.rid.encode_utf16()))
    {
        return Some(i);
    }
    let mut by_label = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.label.as_ref() == Some(named));
    let (i, _) = by_label.next()?;
    by_label.next().is_none().then_some(i)
}

fn is_current_test(check: &AcceptanceCheckRef) -> bool {
    matches!(
        check,
        AcceptanceCheckRef::Test {
            superseded_at_ms: None,
            ..
        }
    )
}

#[derive(Clone, Copy, Debug)]
pub struct ApplyOptions<'a> {
    pub gdd_text: Option<&'a JsString>,
    pub at_ms: f64,
}

/// Apply a review's findings to the ledger: a weak check retires its test (and reopens its row
/// when it was passing), a verbatim quote adds a queued row, and neither can close anything.
pub fn apply_review_findings(
    ledger: &RequirementLedger,
    findings: &ReviewFindings,
    options: ApplyOptions<'_>,
) -> Result<ReviewApplication, JsError> {
    let mut disclosed: Vec<JsString> = findings
        .unreadable
        .iter()
        .map(|u| cat!("unreadable finding: ", clip(u, 160)))
        .collect();
    if !findings.found {
        disclosed.push(
            "the review ended with no findings object, so it reopened and added nothing".into(),
        );
    }
    let mut rows = ledger.rows.clone();
    let mut reopened = Vec::new();
    for finding in &findings.weak_checks {
        let said = cat!("weak check on \"", clip(&finding.rid, 60), "\"");
        let Some(row) = row_index_of(&rows, &finding.rid).and_then(|at| rows.get_mut(at)) else {
            disclosed.push(cat!(said, ": no GDD row has that id"));
            continue;
        };
        if !row_decides(row) {
            disclosed.push(cat!(
                said,
                " (",
                row_ref(row),
                "): the row never blocks (",
                why_never_blocks(row),
                ")"
            ));
            continue;
        }
        if !row.checks.iter().any(is_current_test) {
            let retired = row.checks.iter().any(|c| {
                matches!(
                    c,
                    AcceptanceCheckRef::Test {
                        weak: Some(_),
                        superseded_at_ms: Some(at),
                        ..
                    } if *at == options.at_ms
                )
            });
            disclosed.push(cat!(
                said,
                " (",
                row_ref(row),
                "): it has no current system test",
                if retired {
                    " (this review already retired it)"
                } else {
                    ""
                }
            ));
            continue;
        }
        if reopened.len() >= REVIEW_MAX_REOPENED_ROWS {
            disclosed.push(cat!(
                said,
                " (",
                row_ref(row),
                "): past the ",
                REVIEW_MAX_REOPENED_ROWS.to_string(),
                " rows one review may reopen"
            ));
            continue;
        }
        let mut why = clip(&finding.why, 300);
        if why.is_empty() {
            why = "the independent review gave no reason".into();
        }
        for check in &mut row.checks {
            if let AcceptanceCheckRef::Test {
                superseded_at_ms: superseded @ None,
                weak,
                ..
            } = check
            {
                *weak = Some(why.clone());
                *superseded = Some(options.at_ms);
            }
        }
        // Only a pass rests on the check called weak.
        if row.status == RequirementStatus::Passing {
            row.status = RequirementStatus::Open;
            forget_key(row, "last");
            row.last = None;
        }
        reopened.push(row.clone());
    }

    let mut added = Vec::new();
    let quotes: Vec<JsString> = findings
        .missing
        .iter()
        .map(|m| m.gdd_quote.clone())
        .collect();
    let text = options.gdd_text.filter(|t| {
        let hex: String = Sha256::digest(t.to_string_lossy().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        hex == ledger.gdd_sha256
    });
    if !quotes.is_empty() {
        match text {
            None => disclosed.push(cat!(
                quotes.len().to_string(),
                " missing item(s) not read: the rows were read from another text than the approved \
                 GDD (an amendment not yet re-read), so a quote could not be placed among them: ",
                clip(&super::scope::join(&quotes, " | "), 200)
            )),
            Some(text) => {
                let read = rows_from_quotes(
                    text,
                    &quotes,
                    &rows,
                    &RowsFromQuotesOptions {
                        gdd_sha256: ledger.gdd_sha256.clone(),
                        gdd_revision: ledger.gdd_revision,
                        source: RequirementSource::ReviewAdded,
                    },
                )?;
                for r in &read.rejected {
                    disclosed.push(cat!("missing \"", clip(&r.quote, 100), "\": ", r.reason));
                }
                for row in read.added {
                    if !row_decides(&row) {
                        disclosed.push(cat!(
                            "missing \"",
                            clip(&row.text, 100),
                            "\": a row that never blocks (",
                            why_never_blocks(&row),
                            ")"
                        ));
                    } else if added.len() >= REVIEW_MAX_ADDED_ROWS {
                        disclosed.push(cat!(
                            "missing \"",
                            clip(&row.text, 100),
                            "\": past the ",
                            REVIEW_MAX_ADDED_ROWS.to_string(),
                            " rows one review may add"
                        ));
                    } else {
                        added.push(row);
                    }
                }
            }
        }
    }

    let mut out = ledger.clone();
    if !reopened.is_empty() || !added.is_empty() {
        rows.extend(added.iter().cloned());
        out.rows = rows;
    }
    Ok(ReviewApplication {
        ledger: out,
        reopened,
        added,
        disclosed,
    })
}

/// What the gate did, in a person's words: rows by their GDD label and section.
pub fn review_gate_record(applied: &ReviewApplication, mode: GateMode) -> ReviewGateRecord {
    ReviewGateRecord {
        mode,
        reopened: applied
            .reopened
            .iter()
            .map(|row| {
                // The newest: a test an earlier review retired may still be listed before it.
                let weak = row.checks.iter().rev().find_map(|c| match c {
                    AcceptanceCheckRef::Test { weak: Some(w), .. } => Some(w),
                    _ => None,
                });
                let kept = if row.status == RequirementStatus::Open {
                    JsString::new()
                } else {
                    cat!(" (stays ", row.status.as_str(), ")")
                };
                let why = weak.map_or_else(JsString::new, |w| cat!(" — ", clip(w, 160)));
                cat!(row_ref(row), kept, why)
            })
            .collect(),
        added: applied
            .added
            .iter()
            .map(|row| cat!(row_ref(row), " — \"", clip(&row.text, 160), "\""))
            .collect(),
        disclosed: applied.disclosed.clone(),
    }
}

/// The outcome of a review that changed nothing, with why.
pub fn review_gate_unchanged(why: Vec<JsString>) -> ReviewGateOutcome {
    ReviewGateOutcome {
        disclosed: why,
        ..ReviewGateOutcome::default()
    }
}

/// The outcome the delivery decision reads: row ids.
pub fn review_gate_outcome(applied: &ReviewApplication) -> ReviewGateOutcome {
    ReviewGateOutcome {
        reopened: applied.reopened.iter().map(|r| r.rid.clone()).collect(),
        added: applied.added.iter().map(|r| r.rid.clone()).collect(),
        disclosed: applied.disclosed.clone(),
        changed: applied.reopened.len() + applied.added.len(),
    }
}
