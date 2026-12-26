//! `scope-report.ts`: `/campaign rejudge`.

use std::collections::{HashMap, HashSet};

use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, TerminalKey, worst_terminal};

use super::rows::owned_rows;
use super::{clip, iso, join};
use crate::campaign::campaign_storage::{StoredJudgement, codec};
use crate::campaign::model::{Campaign, CampaignMilestone, MilestoneStatus, VisualEvidence};
use crate::campaign::scope_types::{
    AcceptanceSource, CompileMeasure, GateOutcome, Gates, GreenInput, GreenIntegrity, Judgement,
    RequirementRow, RequirementStatus, RowResult, ScopeGateMode,
};
use crate::campaign::scope_verdict::{judge_milestone, legacy_run_integrity};

/// A milestone's lineage tip as the task manager holds it.
#[derive(Clone, Debug, Default)]
pub struct RecordedTip {
    pub status: String,
    pub result: Option<JsString>,
    /// `verification.runIntegrity`; a key nobody defined is no `worst`.
    pub run_integrity: Option<GreenIntegrity>,
}

/// `system_stamps_in`.
pub type StampDecoder<'a> = &'a dyn Fn(&JsString) -> Vec<Option<TerminalKey>>;

pub struct RejudgeDeps<'a> {
    /// Every stored verdict of the campaign, oldest first.
    pub judgements: &'a [StoredJudgement],
    pub sources: &'a [AcceptanceSource],
    pub tip_of: &'a dyn Fn(&CampaignMilestone) -> Option<RecordedTip>,
    pub stamps_in: StampDecoder<'a>,
    /// The worker's result reads as a terminal failure.
    pub prose_failure: &'a dyn Fn(&JsString) -> bool,
    pub mode: ScopeGateMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejudgedFrom {
    Stored,
    Record,
}

impl RejudgedFrom {
    pub fn as_str(self) -> &'static str {
        match self {
            RejudgedFrom::Stored => "stored",
            RejudgedFrom::Record => "record",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RejudgedMilestone {
    pub id: String,
    pub title: JsString,
    pub stored: MilestoneStatus,
    pub parked: bool,
    /// Absent when the milestone never settled.
    pub judgement: Option<Judgement>,
    pub from: Option<RejudgedFrom>,
    pub stored_at_ms: Option<f64>,
    /// For a stored verdict: whether replaying its stored input gives the same verdict.
    pub agrees: Option<bool>,
    /// Why it was not judged.
    pub note: Option<JsString>,
}

const UNRECORDED_REVISION: &str = "an unrecorded revision";

/// The carried key, else the system's stamps; a run that did not complete did not finish clean.
fn recorded_integrity(
    tip: Option<&RecordedTip>,
    stamps_in: StampDecoder<'_>,
) -> Option<GreenIntegrity> {
    let tip = tip?;
    if let Some(carried) = &tip.run_integrity
        && carried.worst.is_some()
    {
        return Some(carried.clone());
    }
    let legacy: RunIntegrity = legacy_run_integrity(tip.result.as_ref(), stamps_in);
    let settled = match tip.status.as_str() {
        "cancelled" => TerminalKey::Interrupted,
        "failed" | "blocked" => TerminalKey::Error,
        _ => return Some(legacy.into()),
    };
    let keys: Vec<TerminalKey> = legacy
        .terminal_keys
        .iter()
        .copied()
        .filter(|k| *k != TerminalKey::Done)
        .chain([settled])
        .collect();
    let worst = worst_terminal(keys.iter().copied()).unwrap_or(settled);
    let mut out = GreenIntegrity::from(legacy);
    out.terminal_keys = keys;
    out.worst = Some(worst);
    Some(out)
}

/// The four completion gates as the milestone recorded them.
fn recorded_gates(m: &CampaignMilestone) -> Gates {
    let passed = |bounced: Option<bool>| (bounced != Some(true)).then_some(GateOutcome::Pass);
    let visual_evidence = match m.evidence.visual_evidence {
        Some(VisualEvidence::Observed) => Some(GateOutcome::Pass),
        Some(VisualEvidence::NoneGateNotDemanded) => Some(GateOutcome::NotArmed),
        Some(VisualEvidence::NoneGateSpent) => Some(GateOutcome::Fail),
        None => passed(m.budgets.visual_evidence_bounced),
    };
    Gates {
        visual_evidence,
        no_work: passed(m.budgets.no_work_bounced),
        art: passed(m.budgets.art_bounced),
        pros_only: passed(m.budgets.pros_only_bounced),
    }
}

fn nonempty(value: Option<&JsString>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// The judge's input rebuilt from what the campaign and its tasks recorded.
fn input_from_record(
    campaign: &Campaign,
    index: usize,
    m: &CampaignMilestone,
    deps: &RejudgeDeps<'_>,
) -> GreenInput {
    let ledger = campaign.requirements.as_ref();
    let own: Vec<RequirementRow> = owned_rows(ledger, &m.spec.id)
        .into_iter()
        .cloned()
        .collect();
    let earlier: HashSet<&str> = campaign
        .milestones
        .iter()
        .take(index)
        .map(|x| x.spec.id.as_str())
        .collect();
    let regression: Vec<RequirementRow> = ledger
        .iter()
        .flat_map(|l| &l.rows)
        .filter(|r| {
            r.owner.as_deref().is_some_and(|o| earlier.contains(o))
                && r.status == RequirementStatus::Passing
        })
        .cloned()
        .collect();
    let mut results: Vec<(String, RowResult)> = Vec::new();
    for row in own.iter().chain(&regression) {
        let Some(last) = &row.last else { continue };
        match results.iter_mut().find(|(rid, _)| *rid == row.rid) {
            Some(entry) => entry.1 = last.clone(),
            None => results.push((row.rid.clone(), last.clone())),
        }
    }
    let tip = (deps.tip_of)(m);
    let compile = match &m.evidence.compile_verdict {
        Some(c) => CompileMeasure {
            ran: c.ran,
            ok: c.ran && c.ok && c.refused.is_none(),
            detail: (nonempty(c.detail.as_ref()) || nonempty(c.refused.as_ref()))
                .then(|| c.refused.clone().or_else(|| c.detail.clone()))
                .flatten(),
        },
        None => CompileMeasure {
            ran: false,
            ok: false,
            detail: Some("no compile verdict was recorded for this milestone".into()),
        },
    };
    let integrity = recorded_integrity(tip.as_ref(), deps.stamps_in);
    let prose_failure = tip.as_ref().is_some_and(|t| {
        t.status == "completed" && (deps.prose_failure)(&t.result.clone().unwrap_or_default())
    });
    GreenInput {
        milestone_id: m.spec.id.clone(),
        mode: deps.mode,
        revision: UNRECORDED_REVISION.to_owned(),
        compile,
        tamper: Vec::new(),
        own,
        regression,
        results,
        run: None,
        sources: deps
            .sources
            .iter()
            .filter(|s| s.milestone_id == m.spec.id)
            .cloned()
            .collect(),
        integrity,
        gates: recorded_gates(m),
        prose_failure,
        unbound: None,
    }
}

/// The replayed verdict against the stored one, whose columns were read back unchecked.
fn same_verdict(a: &Judgement, stored: &Value) -> bool {
    let green = stored.get("green").and_then(Value::as_bool);
    let word = |key: &str| {
        stored
            .get(key)
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
    };
    match a {
        Judgement::Green { basis, .. } => {
            green == Some(true) && word("basis").as_deref() == Some(basis.as_str())
        }
        Judgement::NotGreen { state, .. } => {
            green == Some(false) && word("state").as_deref() == Some(state.as_str())
        }
    }
}

/// `if (stored.input)`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Judge every settled milestone again, changing nothing.
pub fn rejudge_campaign(campaign: &Campaign, deps: &RejudgeDeps<'_>) -> Vec<RejudgedMilestone> {
    let mut newest: HashMap<&str, &StoredJudgement> = HashMap::new();
    for j in deps.judgements {
        newest.insert(j.milestone_id.as_str(), j);
    }
    campaign
        .milestones
        .iter()
        .enumerate()
        .map(|(index, m)| {
            let mut out = RejudgedMilestone {
                id: m.spec.id.clone(),
                title: m.spec.title.clone(),
                stored: m.status,
                parked: m.evidence.parked.is_some(),
                judgement: None,
                from: None,
                stored_at_ms: None,
                agrees: None,
                note: None,
            };
            let stored = newest.get(m.spec.id.as_str()).copied();
            if let Some(stored) = stored
                && let Some(input) = stored.input.as_ref().filter(|v| truthy(v))
            {
                let judgement = judge_milestone(&codec::decode_green_input(input));
                out.agrees = Some(same_verdict(&judgement, &stored.judgement));
                out.judgement = Some(judgement);
                out.from = Some(RejudgedFrom::Stored);
                out.stored_at_ms = Some(stored.at_ms);
                return out;
            }
            if !matches!(m.status, MilestoneStatus::Green | MilestoneStatus::Failed) {
                out.note = Some(cat!(m.status.as_str(), ": never settled, nothing to judge"));
                return out;
            }
            out.note = stored
                .and_then(|s| s.unreadable.as_ref())
                .filter(|u| !u.is_empty())
                .map(|u| {
                    cat!(
                        "its stored verdict cannot be replayed (",
                        clip(u, 120),
                        "); rebuilt from the record"
                    )
                });
            out.judgement = Some(judge_milestone(&input_from_record(
                campaign, index, m, deps,
            )));
            out.from = Some(RejudgedFrom::Record);
            out
        })
        .collect()
}

/// `/campaign rejudge`: one line per milestone and, first, how many stored greens would stand.
pub fn format_rejudge(id: &str, judged: &[RejudgedMilestone]) -> Result<JsString, JsError> {
    let green = |j: &RejudgedMilestone| matches!(j.judgement, Some(Judgement::Green { .. }));
    let greens: Vec<&RejudgedMilestone> = judged
        .iter()
        .filter(|j| j.stored == MilestoneStatus::Green)
        .collect();
    let standing = greens.iter().filter(|j| green(j)).count();
    let replayed = judged
        .iter()
        .filter(|j| j.from == Some(RejudgedFrom::Stored))
        .count();
    let rebuilt = judged
        .iter()
        .filter(|j| j.from == Some(RejudgedFrom::Record))
        .count();
    let mut lines: Vec<JsString> = vec![
        cat!(
            "⚖️ *Re-judged* `",
            id,
            "` — read-only: nothing was stored, sent or changed"
        ),
        format!(
            "**{standing} of {} stored greens would be green under the scope gate** \
             ({replayed} replayed from stored verdicts, {rebuilt} rebuilt from the record)",
            greens.len()
        )
        .as_str()
        .into(),
    ];
    for j in judged {
        let was = format!(
            "{}{}",
            j.stored.as_str(),
            if j.parked { " (PARKED)" } else { "" }
        );
        let Some(judgement) = &j.judgement else {
            lines.push(cat!(
                "• ",
                j.id,
                " ",
                j.title,
                " — ",
                was,
                ": not judged (",
                j.note
                    .clone()
                    .unwrap_or_else(|| "no reason recorded".into()),
                ")",
            ));
            continue;
        };
        let from = if j.from == Some(RejudgedFrom::Stored) {
            let agrees = if j.agrees == Some(true) {
                "the replay agrees"
            } else {
                "the replay DIFFERS from the stored verdict"
            };
            cat!(
                "replayed from the verdict stored ",
                iso(j.stored_at_ms.unwrap_or(0.0))?,
                ": ",
                agrees
            )
        } else {
            "rebuilt from the record".into()
        };
        let (verdict, why) = match judgement {
            Judgement::Green { basis, caveats } => {
                let why = match caveats.first() {
                    Some(c) => cat!(": ", clip(c, 200)),
                    None => JsString::new(),
                };
                (format!("green ({})", basis.as_str()), why)
            }
            Judgement::NotGreen { state, reasons } => {
                let first = reasons
                    .first()
                    .map_or_else(|| "no reason recorded".into(), |r| r.detail.clone());
                let extra = if reasons.len() > 1 {
                    format!(" (+{} more)", reasons.len() - 1)
                } else {
                    String::new()
                };
                (
                    format!("NOT green ({})", state.as_str()),
                    cat!(": ", clip(&first, 220), extra),
                )
            }
        };
        let note = match j.note.as_ref().filter(|n| !n.is_empty()) {
            Some(n) => cat!(" [", n, "]"),
            None => JsString::new(),
        };
        lines.push(cat!(
            "• ",
            j.id,
            " ",
            j.title,
            " — stored ",
            was,
            " → ",
            verdict,
            ", ",
            from,
            why,
            note
        ));
    }
    if rebuilt > 0 {
        lines.push(JsString::new());
        lines.push(
            "A verdict rebuilt from the record reads how the run ended from the carried key or \
             the system's own stamps, the compile and gate outcomes the milestone recorded, and \
             the ledger's rows; an outcome nobody recorded is not a pass."
                .into(),
        );
    }
    Ok(join(&lines, "\n"))
}
