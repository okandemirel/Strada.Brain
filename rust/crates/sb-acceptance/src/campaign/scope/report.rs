//! `scope-report.ts`: what a person reads about milestones and verdicts.

use sb_js::{JsError, JsString, slice16};

use super::rows::{
    count_rows, describe_row_counts, ledger_lines, owned_rows, queued_rows, row_label,
};
use super::{clip, join, lower, trimmed};
use crate::campaign::model::{Campaign, CampaignMilestone, MilestoneStatus};
use crate::campaign::scope_types::{
    AcceptanceCheckRef, AcceptanceSource, JudgementBasis, RequirementRow, RequirementStatus,
    ScopeGateMode, ScopeVerdictRecord, WriterIndependence,
};

fn head(value: &str, units: i64) -> JsString {
    slice16(value, 0, Some(units)).as_ref().into()
}

fn more(count: usize) -> String {
    if count > 3 {
        format!(" (+{} more)", count - 3)
    } else {
        String::new()
    }
}

/// The scope gate's last verdict on a milestone, in one sentence.
pub fn describe_scope_verdict(v: &ScopeVerdictRecord) -> JsString {
    let shadow = v.mode == ScopeGateMode::Shadow;
    let how = if shadow {
        "scope gate (shadow, not acted on)".to_owned()
    } else {
        format!("scope gate ({})", v.mode.as_str())
    };
    let on = if v.revision.is_empty() {
        JsString::new()
    } else {
        cat!(" on ", head(&v.revision, 8))
    };
    if v.green {
        let basis = v.basis.map_or("basis not recorded", |b| b.as_str());
        return cat!(how, ": green", on, " (", basis, ")");
    }
    let first = match v.reasons.first() {
        Some(r) => cat!(": ", clip(&r.detail, 160)),
        None => JsString::new(),
    };
    let extra = if v.reasons.len() > 1 {
        format!(" (+{} more)", v.reasons.len() - 1)
    } else {
        String::new()
    };
    let verdict = if shadow {
        "would NOT be green"
    } else {
        "NOT green"
    };
    let state = v.state.map_or("class not recorded", |s| s.as_str());
    cat!(how, ": ", verdict, on, " — ", state, first, extra)
}

/// Each distinct writer of a milestone's checks: "provider:model (independence)", and whether it
/// is the worker's own model.
fn writers_of(sources: &[AcceptanceSource]) -> Vec<(String, bool)> {
    let mut seen: Vec<(String, bool)> = Vec::new();
    for file in sources {
        let writers =
            std::iter::once(Some(&file.writer)).chain(file.tests.iter().map(|t| t.writer.as_ref()));
        for w in writers.flatten() {
            let name = format!("{}:{} ({})", w.provider, w.model, w.independence.as_str());
            let same = w.independence == WriterIndependence::SameModel;
            match seen.iter_mut().find(|(n, _)| *n == name) {
                Some(entry) => entry.1 = same,
                None => seen.push((name, same)),
            }
        }
    }
    seen
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MilestoneScopeReport {
    /// The park marker, which leads the milestone's line.
    pub lead: Option<JsString>,
    /// Short marks for the milestone's line.
    pub marks: Vec<JsString>,
    /// Sentences for "how these greens were reached".
    pub caveats: Vec<JsString>,
}

/// What the delivery report says about one milestone's scope.
pub fn milestone_scope_report(
    campaign: &Campaign,
    m: &CampaignMilestone,
    sources: &[AcceptanceSource],
) -> MilestoneScopeReport {
    let title = &m.spec.title;
    let mut out = MilestoneScopeReport::default();
    if let Some(parked) = &m.evidence.parked {
        out.lead = Some(cat!(
            "PARKED — ",
            parked.queued.len().to_string(),
            " row(s) queued for later sprints",
        ));
        let reasons = if parked.reasons.is_empty() {
            "no reason recorded".into()
        } else {
            let first: Vec<JsString> = parked
                .reasons
                .iter()
                .take(3)
                .map(|r| clip(&r.detail, 200))
                .collect();
            join(&first, "; ")
        };
        out.caveats.push(cat!(
            title,
            ": parked when its budget ran out — ",
            reasons,
            more(parked.reasons.len()),
        ));
    }
    if let Some(ledger) = &campaign.requirements {
        let rows = owned_rows(Some(ledger), &m.spec.id);
        out.marks.push(if rows.is_empty() {
            "owns no GDD rows".into()
        } else {
            cat!(
                "GDD rows: ",
                describe_row_counts(&count_rows(rows.iter().copied()))
            )
        });
    }
    if m.evidence.judgement_basis == Some(JudgementBasis::Legacy) {
        out.marks.push("basis: legacy".into());
        if m.status == MilestoneStatus::Green {
            out.caveats.push(cat!(
                title,
                ": went green before the scope gate existed — its GDD rows were not judged then",
            ));
        }
    } else if let Some(basis) = m
        .evidence
        .scope_verdict
        .as_ref()
        .filter(|v| v.green)
        .and_then(|v| v.basis)
    {
        out.marks.push(cat!("basis: ", basis.as_str()));
    }
    let writers = writers_of(sources);
    if !writers.is_empty() {
        let names: Vec<&str> = writers.iter().map(|w| w.0.as_str()).collect();
        out.marks.push(cat!("checks by ", names.join(", ")));
    }
    for (name, _) in writers.iter().filter(|w| w.1) {
        let name = name.strip_suffix(" (same-model)").unwrap_or(name);
        out.caveats.push(cat!(
            title,
            ": its checks were written by ",
            name,
            ", the same model that worked on it — a pass shows the rows hold, not that someone \
             else checked them",
        ));
    }
    if let Some(v) = &m.evidence.scope_verdict {
        out.marks.push(describe_scope_verdict(v));
        let shadow = if v.mode == ScopeGateMode::Shadow {
            " (shadow, not acted on)"
        } else {
            ""
        };
        let prefix = cat!(title, ": scope gate", shadow);
        if v.green {
            for c in v.caveats.iter().flatten() {
                out.caveats.push(cat!(prefix, ": ", clip(c, 300)));
            }
        } else if !v.reasons.is_empty() {
            let first: Vec<JsString> = v
                .reasons
                .iter()
                .take(3)
                .map(|r| clip(&r.detail, 240))
                .collect();
            out.caveats.push(cat!(
                prefix,
                ": ",
                join(&first, "; "),
                more(v.reasons.len())
            ));
        }
    }
    out
}

/// The campaign-wide block of the delivery report.
pub fn campaign_scope_block(
    campaign: &Campaign,
    mode: ScopeGateMode,
) -> Result<Vec<JsString>, JsError> {
    if campaign.requirements_unreadable == Some(true) {
        return Ok(vec![
            "⚠️ The GDD's requirement ledger could not be read — no GDD row is reported here, and \
             none was proven."
                .into(),
        ]);
    }
    if let Some(ledger) = &campaign.requirements {
        let mut out: Vec<JsString> = vec!["**GDD requirement rows:**".into()];
        out.extend(ledger_lines(ledger)?.iter().map(|l| cat!("- ", l)));
        return Ok(out);
    }
    if mode != ScopeGateMode::Off {
        return Ok(vec![
            format!(
                "Scope gate {}: this campaign has no requirement ledger yet, so no milestone was \
                 judged on its GDD rows.",
                mode.as_str()
            )
            .as_str()
            .into(),
        ]);
    }
    Ok(Vec::new())
}

const ROWS_LISTED: usize = 30;

fn row_line(row: &RequirementRow) -> JsString {
    let test = row.checks.iter().find(|c| {
        matches!(
            c,
            AcceptanceCheckRef::Test {
                superseded_at_ms: None,
                ..
            }
        )
    });
    let place = match row.section_number.as_ref().filter(|n| !n.is_empty()) {
        Some(n) => cat!("§", n),
        None => clip(&row.section, 40),
    };
    let mut parts = vec![cat!(
        "• ",
        row_label(row),
        " · ",
        place,
        " · ",
        row.status.as_str(),
        " — \"",
        clip(&row.text, 140),
        "\"",
    )];
    if let Some(AcceptanceCheckRef::Test {
        test_name, weak, ..
    }) = test
    {
        let weak = match weak.as_ref().filter(|w| !w.is_empty()) {
            Some(w) => cat!(" (called weak: ", clip(w, 80), ")"),
            None => JsString::new(),
        };
        parts.push(cat!("test `", test_name, "`", weak));
    }
    if let Some(last) = &row.last {
        parts.push(cat!(
            "last: ",
            last.outcome.as_str(),
            " on ",
            head(&last.revision, 8),
            ": ",
            clip(&last.detail, 160),
        ));
    }
    if row.status == RequirementStatus::Waived {
        let by = row.waiver.as_ref().map_or("?", |w| w.user_id.as_str());
        let reason = row
            .waiver
            .as_ref()
            .map_or_else(|| "no reason recorded".into(), |w| w.reason.clone());
        parts.push(cat!("waived by ", by, ": ", clip(&reason, 160)));
    }
    if row.status == RequirementStatus::Excluded
        && let Some(why) = row.excluded_because.as_ref().filter(|w| !w.is_empty())
    {
        parts.push(cat!("excluded: ", clip(why, 120)));
    }
    join(&parts, " · ")
}

/// `/campaign rows [milestone]`: the ledger by milestone, or one milestone's rows.
pub fn format_rows(
    campaign: &Campaign,
    milestone_id: Option<&JsString>,
    mode: ScopeGateMode,
) -> Result<JsString, JsError> {
    let id = &campaign.id;
    if campaign.requirements_unreadable == Some(true) {
        return Ok(cat!(
            "⚠️ Campaign `",
            id,
            "`: the requirement ledger could not be read — no row can be listed.",
        ));
    }
    let Some(ledger) = &campaign.requirements else {
        return Ok(cat!(
            "Campaign `",
            id,
            "` has no requirement ledger yet — no GDD row is tracked (scope gate ",
            mode.as_str(),
            ").",
        ));
    };
    let wanted = milestone_id.map(|m| lower(&trimmed(m)));
    let parked = |m: &CampaignMilestone| {
        if m.evidence.parked.is_some() {
            " (PARKED)"
        } else {
            ""
        }
    };
    let Some(wanted) = wanted.filter(|w| !w.is_empty()) else {
        let mut lines: Vec<JsString> = vec![cat!("📋 *GDD rows* — campaign `", id, "`")];
        lines.extend(ledger_lines(ledger)?);
        lines.push(JsString::new());
        for m in &campaign.milestones {
            let rows = owned_rows(Some(ledger), &m.spec.id);
            let counted = if rows.is_empty() {
                "owns no GDD rows".to_owned()
            } else {
                describe_row_counts(&count_rows(rows.iter().copied()))
            };
            lines.push(cat!(
                "• ",
                m.spec.id,
                " ",
                m.spec.title,
                parked(m),
                " — ",
                counted
            ));
        }
        lines.push(JsString::new());
        lines.push(
            "`/campaign rows <milestone>` lists one milestone's rows; `/campaign rows queued` the \
             rows nobody owns."
                .into(),
        );
        return Ok(join(&lines, "\n"));
    };
    let title: JsString;
    let rows: Vec<&RequirementRow>;
    if wanted == "queued" {
        title = "queued with no owner".into();
        rows = queued_rows(ledger);
    } else {
        let Some(m) = campaign
            .milestones
            .iter()
            .find(|x| lower(&x.spec.id.as_str().into()) == wanted)
        else {
            let ids: Vec<&str> = campaign
                .milestones
                .iter()
                .map(|x| x.spec.id.as_str())
                .collect();
            return Ok(cat!(
                "Campaign `",
                id,
                "` has no milestone ",
                milestone_id.cloned().unwrap_or_default(),
                " — its milestones are ",
                ids.join(", "),
                ".",
            ));
        };
        title = cat!(m.spec.id, " ", m.spec.title, parked(m));
        rows = owned_rows(Some(ledger), &m.spec.id);
    }
    let counted = if rows.is_empty() {
        "none".to_owned()
    } else {
        describe_row_counts(&count_rows(rows.iter().copied()))
    };
    let mut lines = vec![cat!("📋 *GDD rows* — ", title, ": ", counted)];
    lines.extend(rows.iter().take(ROWS_LISTED).map(|r| row_line(r)));
    if rows.len() > ROWS_LISTED {
        lines.push(
            format!("…and {} more.", rows.len() - ROWS_LISTED)
                .as_str()
                .into(),
        );
    }
    Ok(join(&lines, "\n"))
}
