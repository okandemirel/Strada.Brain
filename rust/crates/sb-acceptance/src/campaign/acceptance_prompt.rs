//! `campaign/acceptance-prompt.ts`: the GDD rows a sprint is judged on, in the prompt it is
//! submitted with.
//!
//! A milestone is decided by system-written checks of its own GDD rows; a worker that never sees
//! those rows builds to its own reading of the document and finds out at the bounce.
//!
//! Pure: the caller passes the ledger, the milestone and the mode.

use std::collections::{HashMap, HashSet};

use sb_js::number::number_to_string;
use sb_js::{JsString, len16};

use super::model::CampaignMilestone;
use super::scope_types::{
    ACCEPTANCE_DIR, AcceptanceCheckRef, GreenReasonCode, RequirementLedger, RequirementRow,
    RowOutcome, ScopeGateMode,
};
use super::scope_verdict::{clip, row_decides};

pub const ACCEPTANCE_BLOCK_OPEN: &str = "<<ACCEPTANCE — GDD rules this sprint is judged on>>";
pub const ACCEPTANCE_BLOCK_CLOSE: &str = "<</ACCEPTANCE>>";
/// The whole block, markers included.
pub const ACCEPTANCE_BLOCK_MAX_CHARS: f64 = 6_000.0;
/// The line a worker writes to contest a check: `ACCEPTANCE DISPUTE <test name or row id>:
/// <reason>`, among the last lines of its report.
pub const ACCEPTANCE_DISPUTE_PREFIX: &str = "ACCEPTANCE DISPUTE";

const FAILURE_MESSAGE_CHARS: usize = 200;
/// A row is a GDD sentence; a paragraph-long one is cut so one row cannot spend the whole block.
const ROW_TEXT_CHARS: usize = 500;
/// Kept for the line that names the rows past the cap.
const OVERFLOW_RESERVE: f64 = 800.0;

/// Text with its white space run together, not cut.
fn flat(text: &JsString) -> JsString {
    clip(text, usize::MAX)
}

/// The rows this milestone's next prompt shows, in the order the milestone lists them. A row it
/// lists stays unless the row itself names another owner; a row naming this milestone counts even
/// when the list missed it.
pub fn rows_to_show_for(
    ledger: &RequirementLedger,
    milestone: &CampaignMilestone,
) -> Vec<RequirementRow> {
    let id = milestone.spec.id.as_str();
    let by_rid: HashMap<&str, &RequirementRow> =
        ledger.rows.iter().map(|r| (r.rid.as_str(), r)).collect();
    let listed = milestone.spec.requirement_ids.iter().flatten();
    let listed = listed.filter_map(|rid| by_rid.get(rid.as_str()).copied());
    let owned = ledger
        .rows
        .iter()
        .filter(|r| r.owner.as_deref() == Some(id));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for row in listed.chain(owned) {
        if seen.contains(row.rid.as_str()) || row.owner.as_ref().is_some_and(|o| o != id) {
            continue;
        }
        // The judge's own rule, so the sprint is shown the rows it is judged on.
        if !row_decides(row) {
            continue;
        }
        seen.insert(row.rid.as_str());
        out.push(row.clone());
    }
    out
}

/// The rows the milestone's current attempt is judged on: those its prompt was built with. An
/// attempt with no record is judged on its rows as owned.
pub fn rows_judged_for(
    ledger: &RequirementLedger,
    milestone: &CampaignMilestone,
) -> Vec<RequirementRow> {
    let mut rows = rows_to_show_for(ledger, milestone);
    if let Some(prompted) = &milestone.evidence.prompted_requirement_ids {
        rows.retain(|row| prompted.contains(&row.rid));
    }
    rows
}

/// The rows the next submit shows and the current attempt's prompt did not.
pub fn rows_awaiting_prompt(
    ledger: &RequirementLedger,
    milestone: &CampaignMilestone,
) -> Vec<RequirementRow> {
    let Some(prompted) = &milestone.evidence.prompted_requirement_ids else {
        return Vec::new();
    };
    let mut rows = rows_to_show_for(ledger, milestone);
    rows.retain(|row| !prompted.contains(&row.rid));
    rows
}

/// What a submit records as its prompt's rows. None when the gate is off or the campaign holds no
/// ledger: no block was shown.
pub fn prompted_requirement_ids(
    requirements: Option<&RequirementLedger>,
    milestone: &CampaignMilestone,
    mode: ScopeGateMode,
) -> Vec<String> {
    match requirements {
        Some(ledger) if mode != ScopeGateMode::Off => rows_to_show_for(ledger, milestone)
            .into_iter()
            .map(|row| row.rid)
            .collect(),
        _ => Vec::new(),
    }
}

/// What the last verdict could not observe, per row, in the verdict's order: the `row-unbound`
/// reasons, whose detail is the observable the test writer asked for.
pub fn unbound_rows_of(milestone: &CampaignMilestone) -> Vec<(String, JsString)> {
    let mut out: Vec<(String, JsString)> = Vec::new();
    let reasons = milestone
        .evidence
        .scope_verdict
        .iter()
        .flat_map(|v| &v.reasons);
    for reason in reasons {
        if reason.code == GreenReasonCode::RowUnbound
            && let Some(rid) = &reason.rid
            && !out.iter().any(|(known, _)| known == rid)
        {
            out.push((rid.clone(), clip(&reason.detail, FAILURE_MESSAGE_CHARS)));
        }
    }
    out
}

/// Failing first, then rows with nothing that passes yet, then passing ones.
fn urgency(row: &RequirementRow) -> u8 {
    match row.last.as_ref().map(|last| last.outcome) {
        Some(RowOutcome::Fail) => 0,
        None => 2,
        Some(RowOutcome::Pass) => 3,
        Some(_) => 1,
    }
}

fn current_test_name(row: &RequirementRow) -> Option<&str> {
    row.checks.iter().find_map(|check| match check {
        AcceptanceCheckRef::Test {
            test_name,
            superseded_at_ms: None,
            ..
        } => Some(test_name.as_str()),
        _ => None,
    })
}

fn row_id(row: &RequirementRow) -> JsString {
    match row.label.as_ref().filter(|label| !label.is_empty()) {
        Some(label) => {
            let mut out = label.clone();
            out.push_str(&format!(" ({})", row.rid));
            out
        }
        None => row.rid.as_str().into(),
    }
}

fn render_row(row: &RequirementRow, unbound: &[(String, JsString)], gdd_saved: bool) -> JsString {
    let mut out = JsString::from("- ");
    out.push(&row_id(row));
    out.push_str(" · \"");
    out.push(&flat(&row.section));
    out.push_str("\"");
    // A line number locates a row only in a file that holds the GDD.
    if gdd_saved {
        out.push_str(&format!(", GDD line {}", number_to_string(row.line)));
    }
    out.push_str(": \"");
    out.push(&clip(&row.text, ROW_TEXT_CHARS));
    out.push_str("\"\n  ");
    if let Some(test) = current_test_name(row) {
        out.push_str(&format!("test {test} · "));
    }
    match &row.last {
        None => out.push_str("last: not measured yet"),
        Some(last) => {
            out.push_str(&format!("last: {} on ", last.outcome.as_str()));
            out.push(&JsString::from(last.revision.as_str()).slice(0, Some(8)));
            if last.outcome != RowOutcome::Pass {
                let said = clip(&last.detail, FAILURE_MESSAGE_CHARS);
                if !said.is_empty() {
                    out.push_str(" — ");
                    out.push(&said);
                }
            }
        }
    }
    if let Some((_, expose)) = unbound.iter().find(|(rid, _)| *rid == row.rid) {
        out.push_str(" · expose: ");
        out.push(expose);
    }
    out
}

fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// "N more row(s)" with as many ids as fit in `room`, so a cut row is named, not dropped.
fn overflow_line(rows: &[&RequirementRow], room: f64) -> JsString {
    let lead = format!("Not shown, for length: {} more row(s) — ", rows.len());
    let ids: Vec<JsString> = rows
        .iter()
        .map(|r| r.label.clone().unwrap_or_else(|| r.rid.as_str().into()))
        .collect();
    let render = |n: usize| {
        let mut names = ids.get(..n).unwrap_or(&ids).to_vec();
        if n != ids.len() {
            names.push(format!("… and {} more", ids.len() - n).as_str().into());
        }
        let mut out = JsString::from(lead.as_str());
        out.push(&join(&names, ", "));
        out.push_str(".");
        out
    };
    let mut n = 0;
    let mut used = len16(&lead);
    for id in &ids {
        if (used + id.len() + 2) as f64 > room {
            break;
        }
        used += id.len() + 2;
        n += 1;
    }
    while n > 0 && render(n).len() as f64 > room {
        n -= 1;
    }
    render(n)
}

pub struct AcceptanceBlockInput<'a> {
    pub mode: ScopeGateMode,
    pub rows: &'a [RequirementRow],
    /// The campaign's GDD file; `None` when no file in the project holds the GDD.
    pub gdd_path: Option<&'a str>,
    pub unbound: &'a [(String, JsString)],
    pub max_chars: Option<f64>,
}

/// The block, or "" when the gate is off or the milestone is judged on no rows.
pub fn acceptance_block(input: &AcceptanceBlockInput<'_>) -> JsString {
    if input.mode == ScopeGateMode::Off || input.rows.is_empty() {
        return JsString::new();
    }
    let unbound = input.unbound;
    let max = input.max_chars.unwrap_or(ACCEPTANCE_BLOCK_MAX_CHARS);
    let place = if input.mode == ScopeGateMode::On {
        format!(
            "The checks are committed in {ACCEPTANCE_DIR}/ by the system. Run them as you like; never edit, move or delete \
             anything in that folder: it is read-only and system-owned, the write-back refuses any change there, and a \
             changed file is restored and counted against the sprint."
        )
    } else {
        format!(
            "The system writes the checks to {ACCEPTANCE_DIR}/ and runs them itself when the sprint settles, so they are \
             not in your workspace. That folder is read-only and system-owned: the write-back refuses any change there."
        )
    };
    let gdd_saved = input.gdd_path.is_some();
    let mut head = vec![
        ACCEPTANCE_BLOCK_OPEN,
        "The system judges this milestone on the GDD rows below, in the GDD's own words. A row closes only when its \
         system-written acceptance check passes on the committed tree, and every row that passed before must still pass. \
         Your own tests do not close rows.",
    ];
    // The same notice a text-only gap sprint carries.
    if !gdd_saved {
        head.push(
            "This campaign's GDD is not saved in the project, so no file holds it — do not look for one: a design \
             document in the repo is another document.",
        );
    }
    head.push(&place);
    let head = head.join("\n");
    let mut tail = Vec::new();
    if input
        .rows
        .iter()
        .any(|r| unbound.iter().any(|(rid, _)| *rid == r.rid))
    {
        tail.push(
            "A row marked \"expose:\" is one its check cannot observe through the project's public code yet: make that \
             observable (a public property, an event, a service query) so the row can be measured."
                .to_owned(),
        );
    }
    tail.push(format!(
        "If a check contradicts the GDD sentence it quotes, end your final report with one line per check: \
         {ACCEPTANCE_DISPUTE_PREFIX} <test name or row id>: <why>. A dispute is reviewed; it never passes the row by itself."
    ));
    tail.push(ACCEPTANCE_BLOCK_CLOSE.to_owned());
    let tail = tail.join("\n");

    let mut ordered: Vec<&RequirementRow> = input.rows.iter().collect();
    ordered.sort_by_key(|row| urgency(row));
    let rendered: Vec<JsString> = ordered
        .iter()
        .map(|row| render_row(row, unbound, gdd_saved))
        .collect();
    let fixed = (len16(&head) + len16(&tail) + 2) as f64;
    let fits = |budget: f64| {
        let mut used = 0;
        let mut n = 0;
        for entry in &rendered {
            if (used + entry.len() + 1) as f64 > budget {
                break;
            }
            used += entry.len() + 1;
            n += 1;
        }
        n
    };
    let mut shown = fits(max - fixed);
    let mut lines = vec![JsString::from(head.as_str())];
    if shown == rendered.len() {
        lines.extend(rendered);
    } else {
        shown = fits((max - fixed - OVERFLOW_RESERVE).max(0.0));
        lines.extend(rendered.into_iter().take(shown));
        let rest = ordered.get(shown..).unwrap_or(&[]);
        lines.push(overflow_line(rest, OVERFLOW_RESERVE - 1.0));
    }
    lines.push(tail.as_str().into());
    join(&lines, "\n")
}

/// The block for this milestone's next submit, with its leading separator, or "" (gate off, no
/// readable ledger, no rows).
pub fn acceptance_prompt_for(
    requirements: Option<&RequirementLedger>,
    gdd_path: Option<&str>,
    milestone: &CampaignMilestone,
    mode: ScopeGateMode,
) -> JsString {
    let Some(ledger) = requirements.filter(|_| mode != ScopeGateMode::Off) else {
        return JsString::new();
    };
    let block = acceptance_block(&AcceptanceBlockInput {
        mode,
        rows: &rows_to_show_for(ledger, milestone),
        gdd_path,
        unbound: &unbound_rows_of(milestone),
        max_chars: None,
    });
    if block.is_empty() {
        return block;
    }
    let mut out = JsString::from("\n\n");
    out.push(&block);
    out
}
