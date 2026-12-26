//! `scope-report.ts`: rows.

use sb_js::number::number_to_string;
use sb_js::{JsError, JsString, slice16};

use super::{clip, iso, join};
use crate::campaign::scope_types::{
    RequirementKind, RequirementLedger, RequirementRow, RequirementStatus,
};
use crate::campaign::scope_verdict::row_decides;

/// Whether a row can hold a milestone back: the judge's own rule.
pub fn row_blocks(row: &RequirementRow) -> bool {
    row_decides(row)
}

/// The kinds a system-written acceptance test decides.
pub const TEST_ROW_KINDS: [RequirementKind; 6] = [
    RequirementKind::Rule,
    RequirementKind::Constant,
    RequirementKind::Range,
    RequirementKind::Input,
    RequirementKind::Flow,
    RequirementKind::Screen,
];

/// The rows a milestone owns now, in ledger order.
pub fn owned_rows<'a>(
    ledger: Option<&'a RequirementLedger>,
    milestone_id: &str,
) -> Vec<&'a RequirementRow> {
    ledger
        .map(|l| l.rows.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|r| r.owner.as_deref() == Some(milestone_id))
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowCounts {
    pub total: usize,
    pub passing: usize,
    pub failing: usize,
    pub check_fault: usize,
    pub unmeasured: usize,
    pub open: usize,
    pub waived: usize,
    pub excluded: usize,
    /// Aspirations and look and feel: disclosed, never blocking.
    pub disclosed: usize,
}

pub fn count_rows<'a>(rows: impl IntoIterator<Item = &'a RequirementRow>) -> RowCounts {
    let mut c = RowCounts::default();
    for row in rows {
        c.total += 1;
        if row.status == RequirementStatus::Waived {
            c.waived += 1;
        } else if row.status == RequirementStatus::Excluded {
            c.excluded += 1;
        } else if !row_blocks(row) {
            c.disclosed += 1;
        } else {
            match row.status {
                RequirementStatus::Passing => c.passing += 1,
                RequirementStatus::Failing => c.failing += 1,
                RequirementStatus::CheckFault => c.check_fault += 1,
                RequirementStatus::Unmeasured => c.unmeasured += 1,
                _ => c.open += 1,
            }
        }
    }
    c
}

/// Every status the plan names, zeros included.
pub fn describe_row_counts(c: &RowCounts) -> String {
    let rest: Vec<String> = [
        (c.open, "open"),
        (c.excluded, "excluded"),
        (c.disclosed, "never block (look and feel, aspirations)"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    let tail = if rest.is_empty() {
        String::new()
    } else {
        format!("; {}", rest.join(", "))
    };
    format!(
        "{} passing, {} failing, {} check-fault, {} unmeasured, {} waived (of {}{tail})",
        c.passing, c.failing, c.check_fault, c.unmeasured, c.waived, c.total
    )
}

/// `label ?? rid` of a row.
pub(crate) fn row_label(row: &RequirementRow) -> JsString {
    row.label.clone().unwrap_or_else(|| row.rid.as_str().into())
}

/// The row as a reader finds it in the GDD: its label or id, and where it sits.
pub fn row_ref(row: &RequirementRow) -> JsString {
    let place = match row.section_number.as_ref().filter(|n| !n.is_empty()) {
        Some(n) => cat!("§", n),
        None => row.section.clone(),
    };
    cat!(row_label(row), " (", place, ")")
}

/// Blocking rows nobody owns.
pub fn queued_rows(ledger: &RequirementLedger) -> Vec<&RequirementRow> {
    ledger
        .rows
        .iter()
        .filter(|r| r.owner.is_none() && row_blocks(r))
        .collect()
}

/// The ledger as a whole, for the report and `/campaign rows`.
pub fn ledger_lines(ledger: &RequirementLedger) -> Result<Vec<JsString>, JsError> {
    let sha: JsString = slice16(&ledger.gdd_sha256, 0, Some(8)).as_ref().into();
    let mut lines = vec![cat!(
        ledger.rows.len().to_string(),
        " row(s) read from the approved GDD (",
        sha,
        ", revision ",
        number_to_string(ledger.gdd_revision),
        "): ",
        describe_row_counts(&count_rows(&ledger.rows)),
        "; queued with no owner: ",
        queued_rows(ledger).len().to_string(),
    )];
    let kinds = |kind| ledger.rows.iter().filter(|r| r.kind == kind).count();
    let aspirations = kinds(RequirementKind::Aspiration);
    let looks = kinds(RequirementKind::Judgement);
    if aspirations + looks > 0 {
        lines.push(
            format!(
                "{aspirations} aspiration row(s) (KPIs, budget, schedule) excluded and disclosed; \
                 {looks} look-and-feel row(s) disclosed, never blocking"
            )
            .as_str()
            .into(),
        );
    }
    if ledger.overflow.count > 0.0 {
        let sections = if ledger.overflow.sections.is_empty() {
            JsString::new()
        } else {
            cat!(
                " (in ",
                clip(&join(&ledger.overflow.sections, ", "), 160),
                ")"
            )
        };
        lines.push(cat!(
            number_to_string(ledger.overflow.count),
            " row(s) past the extraction cap were NOT checked",
            sections,
        ));
    }
    for gap in ledger.numbering_gaps.iter().take(5) {
        lines.push(cat!(
            "numbering gap in ",
            gap.series,
            ": ",
            clip(&join(&gap.missing, ", "), 120),
            " — not in the GDD, so not invented (",
            clip(&gap.detail, 120),
            ")",
        ));
    }
    if ledger.llm_added > 0.0 {
        lines.push(cat!(
            number_to_string(ledger.llm_added),
            " row(s) added by the add-only pass, each quoting the GDD verbatim",
        ));
    }
    let waived: Vec<&RequirementRow> = ledger
        .rows
        .iter()
        .filter(|r| r.status == RequirementStatus::Waived)
        .collect();
    for row in waived.iter().take(10) {
        let reason = row
            .waiver
            .as_ref()
            .map_or_else(|| "no reason recorded".into(), |w| w.reason.clone());
        let by = match &row.waiver {
            Some(w) => {
                let day = iso(w.at_ms)?;
                let day = slice16(&day, 0, Some(10));
                cat!(" (", w.user_id, ", ", day.as_ref(), ")")
            }
            None => JsString::new(),
        };
        lines.push(cat!(
            "waived by a person: ",
            row_ref(row),
            " — \"",
            clip(&reason, 160),
            "\"",
            by,
        ));
    }
    if waived.len() > 10 {
        lines.push(
            format!(
                "…and {} more waived row(s) — `/campaign rows`",
                waived.len() - 10
            )
            .as_str()
            .into(),
        );
    }
    let faults: Vec<&RequirementRow> = ledger
        .rows
        .iter()
        .filter(|r| r.status == RequirementStatus::CheckFault)
        .collect();
    if !faults.is_empty() {
        let refs: Vec<JsString> = faults.iter().take(8).map(|r| row_ref(r)).collect();
        lines.push(cat!(
            faults.len().to_string(),
            " row(s) whose system-written check could not be made to work — a person decides: ",
            clip(&join(&refs, ", "), 240),
        ));
    }
    Ok(lines)
}
