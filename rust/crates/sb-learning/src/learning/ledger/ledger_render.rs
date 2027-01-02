//! The ledger as a person reads it (CLI and reports).

use sb_js::date::to_iso_string;
use sb_js::json::Value;
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsError, JsString};

use super::stored::{joined, string_of, time_of};
use super::{ExposureCoverage, InstinctLedgerEntry, LedgerError, SuspectGuidance};

/// `new Date(ms).toISOString()`.
fn iso(ms: f64) -> Result<String, JsError> {
    to_iso_string(ms).ok_or_else(|| JsError {
        kind: sb_js::ErrorKind::RangeError,
        message: "Invalid time value".to_owned(),
    })
}

/// `when(value)` of a value a row holds: `new Date(value).toISOString()`.
fn when_stored(value: Option<&Value>) -> Result<String, JsError> {
    when(value.map(time_of).transpose()?)
}

fn when(ms: Option<f64>) -> Result<String, JsError> {
    match ms {
        None => Ok("unknown".to_owned()),
        Some(ms) => Ok(iso(ms)?.replacen('T', " ", 1).chars().take(19).collect()),
    }
}

pub fn format_duration_ms(ms: f64) -> Result<String, JsError> {
    if ms < 1000.0 {
        return Ok(format!("{} ms", number_to_string(ms)));
    }
    let minutes = ms / 60_000.0;
    if minutes < 60.0 {
        return Ok(format!("{} min", to_fixed(minutes, 1)?));
    }
    let hours = minutes / 60.0;
    if hours < 48.0 {
        return Ok(format!("{} h", to_fixed(hours, 1)?));
    }
    Ok(format!("{} days", to_fixed(hours / 24.0, 1)?))
}

/// The coverage as a person reads it.
pub fn render_exposure_coverage(coverage: &ExposureCoverage) -> Result<String, LedgerError> {
    let n = number_to_string;
    let window = match coverage.since {
        None => "over everything on record".to_owned(),
        Some(since) => format!(
            "since {} (last {})",
            iso(since)?,
            format_duration_ms(coverage.until - since)?
        ),
    };
    if !coverage.measured {
        return Ok([
            format!("Guidance exposure {window}: NOT MEASURED."),
            "No exposure was recorded, so nothing here says whether the guidance this".to_owned(),
            "installation shows is being judged. That is not the same as none of it going"
                .to_owned(),
            "unjudged: it means no exposure reached this log — a producer that does not".to_owned(),
            "report exposures, a fresh database, or no activity in this window.".to_owned(),
        ]
        .join("\n"));
    }
    let pct = to_fixed((coverage.judged / coverage.shown) * 100.0, 0)?;
    let mut lines = vec![
        format!(
            "Guidance exposure {window}: {} exposure(s) recorded, {} judged ({pct}%), {} still unjudged.",
            n(coverage.shown),
            n(coverage.judged),
            n(coverage.unjudged)
        ),
        "An unjudged exposure is guidance that reached a prompt and that nothing ever".to_owned(),
        "reported using or not using — it is invisible to the misfire measurement, so".to_owned(),
        "these are the runs 'no misfires found' does not cover.".to_owned(),
    ];
    if let Some(days) = coverage.retention_days {
        let days = n(days);
        lines.push(if coverage.window_exceeds_retention {
            format!(
                "Exposure rows are kept for {days} day(s), which is LESS than the window asked for — anything older than that was swept and is not counted above."
            )
        } else {
            format!("Exposure rows are kept for {days} day(s), which covers this window.")
        });
    }
    let worst: Vec<_> = coverage
        .per_instinct
        .iter()
        .filter(|r| r.unjudged > 0.0)
        .take(10)
        .collect();
    if !worst.is_empty() {
        lines.push(String::new());
        lines.push("Least measured guidance first:".to_owned());
        for row in worst {
            lines.push(format!(
                "  {}  shown {}, judged {}  (last shown {})",
                row.instinct_id,
                n(row.shown),
                n(row.judged),
                iso(row.last_shown_at)?
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// Lines of text that may hold a lone surrogate.
#[derive(Default)]
struct Lines(Vec<JsString>);

impl Lines {
    fn push(&mut self, line: impl AsRef<str>) {
        self.0.push(line.as_ref().into());
    }

    /// A line of `head`, the text, and `tail`.
    fn around(&mut self, head: &str, text: &JsString, tail: &str) {
        let mut line = JsString::from(head);
        line.push(text);
        line.push_str(tail);
        self.0.push(line);
    }

    fn join(self) -> JsString {
        let mut out = JsString::new();
        for (i, line) in self.0.iter().enumerate() {
            if i > 0 {
                out.push_str("\n");
            }
            out.push(line);
        }
        out
    }
}

/// The whole ledger for one rule, as text.
pub fn render_ledger_entry(entry: &InstinctLedgerEntry) -> Result<JsString, LedgerError> {
    let n = number_to_string;
    let evidence = &entry.evidence;
    let origin = &entry.origin;
    let effect = &entry.effect;
    let mut lines = Lines::default();
    lines.around("", &entry.name, &format!("  [{}]", entry.id));
    lines.push(format!(
        "  type: {}   status: {}   confidence: {}",
        entry.r#type,
        entry.status,
        to_fixed(evidence.confidence, 3)?
    ));
    lines.around("  when: ", &entry.trigger, "");
    lines.around("  then: ", &entry.action, "");

    lines.push("");
    lines.push("WHERE IT CAME FROM");
    lines.push(format!(
        "  created {}{}",
        when_stored(Some(&origin.created_at))?,
        if origin.seeded {
            " (seeded at startup, not learned)"
        } else {
            ""
        }
    ));
    lines.push(format!(
        "  learned in session: {}",
        origin
            .origin_session_id
            .as_deref()
            .unwrap_or("not recorded")
    ));
    lines.push(format!(
        "  from trajectories: {}",
        joined(
            &origin.source_trajectory_ids,
            "entry.origin.sourceTrajectoryIds",
            "none recorded"
        )?
    ));
    lines.push(format!(
        "  owner: {}   scope: {}",
        origin
            .owner
            .as_deref()
            .unwrap_or("nobody (not user-scoped)"),
        origin
            .scope_type
            .as_ref()
            .map_or("unrecorded", |s| s.as_str())
    ));
    let scopes = if origin.scopes.is_empty() {
        "none".to_owned()
    } else {
        origin
            .scopes
            .iter()
            .map(
                |s| match s.scope_type.as_deref().filter(|t| !t.is_empty()) {
                    Some(kind) => format!("{} ({kind})", s.project_path),
                    None => s.project_path.clone(),
                },
            )
            .collect::<Vec<_>>()
            .join(", ")
    };
    lines.push(format!("  scopes: {scopes}"));

    lines.push("");
    lines.push("EVIDENCE");
    if evidence.unmeasured {
        lines.push(
            "  NOT MEASURED — no run outcome and no feedback has ever been recorded for this rule.",
        );
        lines.push("  (That is not the same as clean: nothing has tested it.)");
    } else {
        let shown = if evidence.shown_not_applied > 0.0 {
            format!("shown, not used: {}   ", n(evidence.shown_not_applied))
        } else {
            String::new()
        };
        lines.push(format!(
            "  for: {}   against: {}   {shown}alpha/beta: {}/{}",
            string_of(&evidence.r#for)?,
            n(evidence.against),
            to_fixed(evidence.bayesian_alpha, 1)?,
            to_fixed(evidence.bayesian_beta, 1)?
        ));
        lines.push(format!(
            "  feedback: {}👍 {}👎 {} teaching, {} correction(s)",
            n(evidence.feedback.thumbs_up),
            n(evidence.feedback.thumbs_down),
            n(evidence.feedback.teaching),
            n(evidence.feedback.correction)
        ));
        if evidence.first_negative_at.is_some() {
            lines.push(format!(
                "  first evidence against it: {}; latest: {}",
                when_stored(evidence.first_negative_at.as_ref())?,
                when_stored(evidence.last_negative_at.as_ref())?
            ));
        } else if evidence.negative_evidence_undated {
            lines.push("  evidence against it is COUNTED BUT UNDATED (it predates the credit ledger) — the time-to-stop measure cannot be computed.");
        }
    }

    lines.push("");
    lines.push(format!(
        "RUNS IT INFLUENCED ({} recorded)",
        entry.runs.len()
    ));
    if entry.runs.is_empty() {
        lines.push(if entry.shown_not_applied.is_empty() {
            "  none recorded — no run has settled credit for this rule since the ledger existed."
        } else {
            "  none recorded — no run it was shown to has used it (see below)."
        });
    } else {
        for run in entry.runs.iter().take(10) {
            lines.push(format!(
                "  {}  {}  session {}  verdict {} ({})  confidence {} → {}",
                when_stored(Some(&run.timestamp))?,
                if run.success { "ok    " } else { "FAILED" },
                run.session_id,
                to_fixed(run.verdict_score, 2)?,
                run.source.as_str(),
                to_fixed(run.confidence_before, 3)?,
                to_fixed(run.confidence_after, 3)?
            ));
        }
        if entry.runs.len() > 10 {
            lines.push(format!("  … {} more", entry.runs.len() - 10));
        }
    }

    let not_used = &entry.shown_not_applied;
    if !not_used.is_empty() {
        lines.push("");
        lines.push(format!("SHOWN, NOT USED ({} recorded)", not_used.len()));
        lines.push("  the run was shown it and did not use it: a wasted attempt, not a failure — its action was never tried.");
        for run in not_used.iter().take(10) {
            lines.push(format!(
                "  {}  not used  session {}  confidence {} → {}",
                when_stored(Some(&run.timestamp))?,
                run.session_id,
                to_fixed(run.confidence_before, 3)?,
                to_fixed(run.confidence_after, 3)?
            ));
        }
        if not_used.len() > 10 {
            lines.push(format!("  … {} more", not_used.len() - 10));
        }
    }

    lines.push("");
    lines.push("STATUS CHANGES");
    if entry.timeline.is_empty() {
        lines.push("  none recorded — it has held the same status since it was created.");
    } else {
        for t in &entry.timeline {
            lines.push(format!(
                "  {}  {} → {}  (confidence {})",
                when_stored(Some(&t.at))?,
                t.from_status,
                t.to_status,
                to_fixed(t.confidence_at_transition, 3)?
            ));
            lines.around("      ", &t.reason, "");
        }
    }

    lines.push("");
    lines.push("IS IT STILL HAVING AN EFFECT?");
    lines.around(
        if effect.in_effect {
            "  YES — "
        } else {
            "  NO — "
        },
        &effect.why,
        "",
    );
    if let Some(at) = &effect.retired_at {
        let head = format!("  retired {}", when_stored(Some(at))?);
        match &effect.retired_reason {
            Some(reason) => lines.around(&format!("{head}: "), reason, ""),
            None => lines.push(head),
        }
    }
    if let Some(ms) = effect.ms_from_first_negative_to_retirement {
        lines.push(format!(
            "  time from the first evidence against it to the retirement: {}",
            format_duration_ms(ms)?
        ));
    }
    if let Some(ms) = effect.ms_from_first_negative_to_no_effect {
        lines.push(format!(
            "  time from the first evidence against it to no effect (every carrier stopped): {}",
            format_duration_ms(ms)?
        ));
    } else if let Some(reason) = &effect.no_effect_pending_reason {
        lines.around("  it has NOT stopped having an effect: ", reason, "");
    }
    if let Some(ms) = effect.ms_wrong_and_still_in_effect {
        lines.push(format!(
            "  ⚠️ it has carried evidence against it for {} and is STILL in effect",
            format_duration_ms(ms)?
        ));
    }
    if effect.runs_after_retirement > 0.0 {
        lines.push(format!(
            "  ⚠️ {} run(s) were SHOWN it after it was retired — something is still applying it.",
            n(effect.runs_after_retirement)
        ));
    }
    if effect.runs_settled_after_retirement_exposed_before > 0.0 {
        lines.push(format!(
            "  {} run(s) settled after the retirement but were shown it before — that is the settlement queue, not continued use.",
            n(effect.runs_settled_after_retirement_exposed_before)
        ));
    }
    if effect.runs_after_retirement_exposure_unknown > 0.0 {
        lines.push(format!(
            "  {} run(s) settled after the retirement whose exposure time was never recorded — they cannot be placed on either side.",
            n(effect.runs_after_retirement_exposure_unknown)
        ));
    }
    Ok(lines.join())
}

/// The suspect list, as text.
pub fn render_suspects(rows: &[SuspectGuidance]) -> Result<JsString, LedgerError> {
    if rows.is_empty() {
        return Ok("No guidance currently in effect carries evidence against it.\n(Guidance nobody has measured is not listed — that is unmeasured, not clean.)".into());
    }
    let mut lines = Lines::default();
    lines.push(format!(
        "{} piece(s) of guidance in effect with evidence against them, most suspect first:",
        rows.len()
    ));
    lines.push("");
    for row in rows {
        lines.around(
            &format!("{}  ", row.id),
            &row.name,
            &format!(
                "  [{}, confidence {}]",
                row.status,
                to_fixed(row.confidence, 3)?
            ),
        );
        lines.push(format!("  {}", row.why));
        if let Some(ms) = row.ms_wrong_and_still_in_effect {
            lines.push(format!(
                "  in effect with evidence against it for {}",
                format_duration_ms(ms)?
            ));
        }
        lines.push(format!(
            "  retire it with:  strada learning retire {} --reason \"<why>\"",
            row.id
        ));
        lines.push("");
    }
    let joined = lines.join();
    // `trimEnd()`.
    let units = joined.units();
    let end = units
        .iter()
        .rposition(|&u| !crate::text::is_space(u))
        .map_or(0, |i| i + 1);
    Ok(joined.slice(0, Some(end as i64)))
}
