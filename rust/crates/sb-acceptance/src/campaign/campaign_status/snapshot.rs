use sb_contracts::tasks::types::{ACTIVE_STATUSES, Task};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::{number_to_string, round, to_fixed};

use crate::campaign::campaign_storage::StoredCampaign;
use crate::campaign::campaign_storage::codec::{decode_milestone, encode_milestone, merge};
use crate::campaign::model::{
    CampaignMilestone, CampaignState, CompileVerdict, IndependentReview, MilestoneStatus,
    PlaceholderArt, PlanCoverage,
};
use crate::campaign::playthrough_scenarios::{
    PLAYTHROUGH_SCENARIOS, PlaythroughScenarioEvidence, PlaythroughScenarioResult,
    PlaythroughScenarioStatus, ScenarioFrames, ScenarioPlaythroughEvidence,
};
use crate::campaign::playthrough_verdict::describe_playthrough;
use crate::campaign::scope::{cat, join};
use crate::campaign::scope_report::{
    RowCounts, count_rows, describe_scope_verdict, owned_rows, queued_rows,
};
use crate::campaign::scope_types::{JudgementBasis, ScopeGateMode};
use crate::campaign::types::PlayerBuildEvidence;
use crate::campaign::visual_conformance::describe_visual_acceptance;

#[derive(Clone, Debug, PartialEq)]
pub struct ClaimSummary {
    pub met: usize,
    pub not_met: usize,
    pub unmeasured: usize,
    pub first_not_met: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParkedSummary {
    pub reasons: Vec<JsString>,
    pub queued: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MilestoneStatusSnapshot {
    pub id: String,
    pub title: JsString,
    pub status: MilestoneStatus,
    pub attempts: f64,
    pub max_attempts: f64,
    pub task_id: Option<String>,
    /// Epoch ms when the current run began; absent when it never ran.
    pub started_at_ms: Option<f64>,
    pub time_box_escalations: f64,
    pub compile_verdict: Option<CompileVerdict>,
    pub placeholder_art_at_start: Option<PlaceholderArt>,
    pub structure_refused: bool,
    pub last_structure_finding: Option<JsString>,
    pub result_excerpt: Option<JsString>,
    pub playthrough: Option<JsString>,
    pub build: Option<JsString>,
    /// Accepted, refused, or not measured; present on every milestone.
    pub visual_acceptance: JsString,
    pub gdd_claims: Option<ClaimSummary>,
    pub proofs_missing: Option<Vec<JsString>>,
    pub coverage_closed: Option<bool>,
    pub rows: Option<RowCounts>,
    pub parked: Option<ParkedSummary>,
    pub scope_verdict: Option<JsString>,
    pub judgement_basis: Option<JudgementBasis>,
    /// The milestone's `compileVerdict` and `placeholderArtAtStart` as stored: the original
    /// passes the objects themselves on.
    pub(super) compile_verdict_document: Option<Value>,
    pub(super) placeholder_art_document: Option<Value>,
}

/// What the scope gate runs with: `CampaignManager.scopeGateWiring()`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeGateWiring {
    pub mode: ScopeGateMode,
    pub writer: Option<String>,
    pub runner: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskStatusSnapshot {
    pub id: String,
    pub title: JsString,
    pub status: String,
    pub created_at: f64,
    pub updated_at: f64,
    pub last_progress: Option<JsString>,
    pub last_progress_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequirementSummary {
    pub rows: RowCounts,
    pub queued: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CampaignStatusSnapshot {
    pub id: String,
    pub chat_id: String,
    pub channel_type: String,
    pub state: CampaignState,
    pub project_root: String,
    pub gdd_path: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
    pub current_milestone: f64,
    pub milestones: Vec<MilestoneStatusSnapshot>,
    pub milestone_time_box_ms: f64,
    pub delivery_reported: bool,
    pub auto_revive_at: Option<f64>,
    pub last_error: Option<JsString>,
    /// True when a revive command would act on this campaign.
    pub revivable: bool,
    /// The milestone's own task, when the task manager still knows it.
    pub current_task: Option<TaskStatusSnapshot>,
    /// Every active task on the campaign's chat.
    pub active_tasks: Vec<TaskStatusSnapshot>,
    pub independent_review: Option<IndependentReview>,
    pub plan_coverage: Option<PlanCoverage>,
    /// Present when the gate is not off or the campaign has a ledger.
    pub scope_gate: Option<ScopeGateWiring>,
    pub requirements: Option<RequirementSummary>,
    /// The persisted ledger could not be read, which is not the same as having none.
    pub requirements_unreadable: Option<bool>,
}

pub struct BuildCampaignStatusOptions<'a> {
    pub max_milestone_attempts: f64,
    pub milestone_time_box_ms: f64,
    pub get_task: &'a dyn Fn(&str) -> Option<Task>,
    pub list_tasks: &'a dyn Fn(&str) -> Vec<Task>,
    pub scope_gate: Option<ScopeGateWiring>,
}

/// Whether a revive command would act on this campaign.
pub fn is_revivable(state: CampaignState, milestones: &[CampaignMilestone]) -> bool {
    if state == CampaignState::Failed || state == CampaignState::Cancelled {
        return true;
    }
    state == CampaignState::Done
        && milestones
            .iter()
            .any(|m| m.evidence.structure_refused == Some(true))
}

pub fn snapshot_task(task: &Task) -> TaskStatusSnapshot {
    let last = task.progress.last();
    TaskStatusSnapshot {
        id: task.id.clone(),
        title: task.title.clone(),
        status: task.status.as_str().to_owned(),
        created_at: task.created_at,
        updated_at: task.updated_at,
        last_progress: last.map(|p| p.message.clone()),
        last_progress_at: last.map(|p| p.timestamp),
    }
}

/// The milestone as the original holds it: the stored object with what changed since written
/// over it. Ids repeat only in a hand-edited ladder, so the one at the same place is tried first.
fn document(campaign: &StoredCampaign, index: usize, m: &CampaignMilestone) -> Value {
    let mine = encode_milestone(m);
    let stored = campaign
        .raw
        .milestones
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|items| {
            let same = |item: &&Value| {
                item.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.units().iter().copied().eq(m.spec.id.encode_utf16()))
            };
            items
                .get(index)
                .filter(same)
                .or_else(|| items.iter().find(same))
        });
    match stored {
        Some(raw) => merge(raw, &encode_milestone(&decode_milestone(raw)), &mine),
        None => mine,
    }
}

/// The named scenarios a verdict carries.
/// Only what the status text reads is taken: the first row of each name, and whether every row,
/// of a known name or not, says `not-measured`.
pub fn read_scenarios(stored: &Value) -> Option<Vec<PlaythroughScenarioResult>> {
    let rows = stored.as_array()?;
    let known = || PLAYTHROUGH_SCENARIOS.iter().map(|&(id, _)| id);
    let mut results: Vec<PlaythroughScenarioResult> = Vec::new();
    let mut unnamed = None;
    for row in rows {
        let text = |key: &str| row.get(key).and_then(Value::as_str);
        // A status that is none of the four words reads as `NOT REACHED` does.
        let status = match text("status").map(JsString::to_string_lossy).as_deref() {
            Some("reached") => PlaythroughScenarioStatus::Reached,
            Some("refused") => PlaythroughScenarioStatus::Refused,
            Some("not-measured") => PlaythroughScenarioStatus::NotMeasured,
            _ => PlaythroughScenarioStatus::NotReached,
        };
        let id = text("id").map(JsString::to_string_lossy);
        let Some(id) = known().find(|known| Some(known.as_str()) == id.as_deref()) else {
            if status != PlaythroughScenarioStatus::NotMeasured {
                unnamed = Some(status);
            }
            continue;
        };
        let frames = row
            .get("evidence")
            .and_then(|e| e.get("frames"))
            .map(|f| ScenarioFrames {
                before: f.get("before").and_then(Value::as_number),
                after: f.get("after").and_then(Value::as_number),
            });
        results.push(PlaythroughScenarioResult {
            id,
            status,
            evidence: Some(PlaythroughScenarioEvidence {
                frames,
                ..PlaythroughScenarioEvidence::default()
            }),
            reason: text("reason").cloned(),
        });
    }
    // A name this version does not know has no line. It is put behind a row of every known name,
    // where only the question whether anything was measured reads it.
    if let Some(status) = unnamed {
        let blank = |id, status| PlaythroughScenarioResult {
            id,
            status,
            evidence: None,
            reason: None,
        };
        results.extend(known().map(|id| blank(id, PlaythroughScenarioStatus::NotMeasured)));
        results.extend(known().take(1).map(|id| blank(id, status)));
    }
    Some(results)
}

#[cfg(any(test, feature = "test-hooks"))]
impl MilestoneStatusSnapshot {
    /// A milestone as a status source other than the campaign layer would give it.
    #[must_use]
    pub fn bare(
        id: String,
        title: JsString,
        status: MilestoneStatus,
        attempts: f64,
        max_attempts: f64,
    ) -> Self {
        MilestoneStatusSnapshot {
            id,
            title,
            status,
            attempts,
            max_attempts,
            task_id: None,
            started_at_ms: None,
            time_box_escalations: 0.0,
            compile_verdict: None,
            placeholder_art_at_start: None,
            structure_refused: false,
            last_structure_finding: None,
            result_excerpt: None,
            playthrough: None,
            build: None,
            visual_acceptance: JsString::default(),
            gdd_claims: None,
            proofs_missing: None,
            coverage_closed: None,
            rows: None,
            parked: None,
            scope_verdict: None,
            judgement_basis: None,
            compile_verdict_document: None,
            placeholder_art_document: None,
        }
    }
}

fn milestone_snapshot(
    campaign: &StoredCampaign,
    index: usize,
    m: &CampaignMilestone,
    max_attempts: f64,
) -> MilestoneStatusSnapshot {
    let e = &m.evidence;
    let ledger = campaign.requirements.as_ref();
    let document = document(campaign, index, m);
    MilestoneStatusSnapshot {
        id: m.spec.id.clone(),
        title: m.spec.title.clone(),
        status: m.status,
        attempts: m.budgets.attempts,
        max_attempts,
        task_id: e.task_id.clone(),
        started_at_ms: e.started_at_ms,
        time_box_escalations: m.budgets.time_box_escalations.unwrap_or(0.0),
        compile_verdict: e.compile_verdict.clone(),
        placeholder_art_at_start: e.placeholder_art_at_start.clone(),
        structure_refused: e.structure_refused == Some(true),
        last_structure_finding: e
            .structure_findings
            .as_ref()
            .and_then(|f| f.last().cloned()),
        result_excerpt: e.result_excerpt.clone(),
        visual_acceptance: describe_visual_acceptance(e.visual_verdict.as_ref()),
        playthrough: e.playthrough_verdict.as_ref().map(|evidence| {
            describe_playthrough(Some(&ScenarioPlaythroughEvidence {
                evidence: evidence.clone(),
                scenarios: evidence.scenarios.as_ref().and_then(read_scenarios),
            }))
        }),
        build: e.build_verdict.as_ref().map(describe_build),
        gdd_claims: e
            .gdd_claims
            .as_ref()
            .filter(|c| !c.is_empty())
            .map(|c| summarize_claims(c)),
        proofs_missing: e
            .delivery_proofs_missing
            .as_ref()
            .filter(|p| !p.is_empty())
            .cloned(),
        coverage_closed: (e.coverage_closed == Some(true)).then_some(true),
        rows: ledger.map(|l| count_rows(owned_rows(Some(l), &m.spec.id))),
        parked: e.parked.as_ref().map(|p| ParkedSummary {
            reasons: p.reasons.iter().map(|r| r.detail.clone()).collect(),
            queued: p.queued.len(),
        }),
        scope_verdict: e.scope_verdict.as_ref().map(describe_scope_verdict),
        judgement_basis: e.judgement_basis,
        compile_verdict_document: document.get("compileVerdict").cloned(),
        placeholder_art_document: document.get("placeholderArtAtStart").cloned(),
    }
}

pub fn build_campaign_status(
    campaign: &StoredCampaign,
    opts: &BuildCampaignStatusOptions<'_>,
) -> CampaignStatusSnapshot {
    let ledger = campaign.requirements.as_ref();
    let milestones = campaign
        .milestones
        .iter()
        .enumerate()
        .map(|(i, m)| milestone_snapshot(campaign, i, m, opts.max_milestone_attempts))
        .collect();
    let gate_seen = ledger.is_some() || campaign.requirements_unreadable == Some(true);
    // `campaign.milestones[campaign.currentMilestone]`: only a whole index names an item.
    let index = campaign.current_milestone;
    let current = campaign
        .milestones
        .iter()
        .enumerate()
        .find(|(i, _)| {
            #[allow(clippy::cast_precision_loss)] // an index into a ladder
            let i = *i as f64;
            i == index
        })
        .map(|(_, m)| m);
    let current_task = current
        .and_then(|m| m.evidence.task_id.as_deref())
        .filter(|id| !id.is_empty())
        .and_then(|id| (opts.get_task)(id));
    let active_tasks = (opts.list_tasks)(&campaign.chat_id)
        .iter()
        .filter(|t| ACTIVE_STATUSES.contains(&t.status))
        .map(snapshot_task)
        .collect();
    CampaignStatusSnapshot {
        id: campaign.id.clone(),
        chat_id: campaign.chat_id.clone(),
        channel_type: campaign.channel_type.clone(),
        state: campaign.state,
        project_root: campaign.project_root.clone(),
        gdd_path: campaign.gdd_path.clone(),
        created_at: campaign.created_at,
        updated_at: campaign.updated_at,
        current_milestone: campaign.current_milestone,
        milestones,
        milestone_time_box_ms: opts.milestone_time_box_ms,
        delivery_reported: campaign.delivery.delivery_reported == Some(true),
        auto_revive_at: campaign.auto_revive_at,
        last_error: campaign.last_error.clone(),
        revivable: is_revivable(campaign.state, &campaign.milestones),
        current_task: current_task.as_ref().map(snapshot_task),
        active_tasks,
        independent_review: campaign.delivery.independent_review.clone(),
        plan_coverage: campaign.plan_coverage.clone(),
        scope_gate: opts
            .scope_gate
            .clone()
            .filter(|g| g.mode != ScopeGateMode::Off || gate_seen),
        requirements: ledger.map(|l| RequirementSummary {
            rows: count_rows(&l.rows),
            queued: queued_rows(l).len(),
        }),
        requirements_unreadable: (campaign.requirements_unreadable == Some(true)).then_some(true),
    }
}

fn truthy(s: Option<&JsString>) -> Option<&JsString> {
    s.filter(|s| !s.is_empty())
}

/// One sentence about the player build the campaign ran itself.
pub fn describe_build(b: &PlayerBuildEvidence) -> JsString {
    // The platforms the document asked for and this build is not, said on every outcome.
    let unbuilt = b.unbuilt_targets.as_deref().unwrap_or_default();
    // A verdict persisted before the field existed still carries it as a reason.
    let legacy = if unbuilt.is_empty() {
        b.reasons.as_deref().unwrap_or_default().iter().find(|r| {
            // Failing to run the pattern (V8's stack) cannot happen for this one.
            re!(r"also asks for", "i")
                .test_u(r.units())
                .unwrap_or(false)
        })
    } else {
        None
    };
    let also_asked = if unbuilt.is_empty() {
        truthy(legacy).map_or_else(JsString::new, |l| cat!(" — ", l))
    } else {
        cat!(
            " — the GDD also asks for ",
            join(unbuilt, ", "),
            ", not built here"
        )
    };
    let detail = |or: &str| b.detail.clone().unwrap_or_else(|| or.into());
    if !b.ran {
        return cat!(
            "player build NOT measured — ",
            detail("no builder"),
            also_asked
        );
    }
    if b.ok != Some(true) {
        let reasons = b.reasons.as_deref().unwrap_or_default();
        let shown = join(&reasons[..reasons.len().min(2)], "; ");
        let why = truthy(Some(&shown))
            .or_else(|| truthy(b.detail.as_ref()))
            .cloned()
            .unwrap_or_else(|| "no reason recorded".into());
        return cat!("player build FAILED — ", why, also_asked);
    }
    let shown = |s: &Option<JsString>| s.clone().unwrap_or_else(|| "?".into());
    // `toFixed` throws for no number of one digit.
    let size = to_fixed(b.size_bytes.unwrap_or(0.0) / (1024.0 * 1024.0), 1).unwrap_or_default();
    let took = b.duration_ms.map_or_else(String::new, |ms| {
        format!(", {} s", number_to_string(round(ms / 1000.0)))
    });
    cat!(
        "player built: ",
        shown(&b.artifact_path),
        " (",
        shown(&b.target),
        ", ",
        size,
        " MB",
        took,
        ")",
        also_asked
    )
}

/// Counts over the rendered claim lines.
pub fn summarize_claims(lines: &[JsString]) -> ClaimSummary {
    let mut summary = ClaimSummary {
        met: 0,
        not_met: 0,
        unmeasured: 0,
        first_not_met: None,
    };
    let says = |line: &JsString, pattern: crate::re::Pattern| {
        pattern.test_u(line.units()).unwrap_or(false)
    };
    for line in lines {
        if says(line, re!(": MET — ", "")) {
            summary.met += 1;
        } else if says(line, re!(": NOT MET — ", "")) {
            summary.not_met += 1;
            summary.first_not_met.get_or_insert_with(|| line.clone());
        } else if says(line, re!(": NOT MEASURED — ", "")) {
            summary.unmeasured += 1;
        }
    }
    summary
}
