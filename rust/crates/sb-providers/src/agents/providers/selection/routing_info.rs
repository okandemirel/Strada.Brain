//! `agents/providers/selection/routing-info.ts`: the model of each routing decision, and the text
//! of `/routing info`.

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, PhaseScore, RoutingDecision,
};
use sb_contracts::learning::types::RuntimeArtifact;
use sb_js::JsString;
use sb_js::number::{number_to_string, round, to_fixed};

use super::model_selector::{ActiveInfo, AvailableProvider};
use super::roster_view::RosterView;
use crate::agents::providers::provider_identity::provider_record_key;

/// What names the model behind a seat; every part of it may be missing.
pub trait SeatModels {
    fn get_active_info(&self, _identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(None)
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
}

fn text(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// The model a decision runs. Only a substitution names one itself.
pub fn decision_model(
    provider: &str,
    model: Option<&str>,
    decision_identity: Option<&str>,
    seats: Option<&dyn SeatModels>,
    identity_key: &str,
) -> Result<Option<String>, AppError> {
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        return Ok(Some(model.to_owned()));
    }
    let active = match seats {
        Some(seats) => seats.get_active_info(decision_identity.unwrap_or(identity_key))?,
        None => None,
    };
    if let Some(active) = active
        && let Some(model) = text(&active.model)
        && provider_record_key(active.provider_name.as_deref().unwrap_or(""))
            == provider_record_key(provider)
    {
        return Ok(Some(model.to_owned()));
    }
    let seat = provider_record_key(provider);
    let Some(seats) = seats else {
        return Ok(None);
    };
    Ok(seats
        .list_available()?
        .into_iter()
        .find(|entry| provider_record_key(&entry.name) == seat)
        .and_then(|entry| entry.default_model))
}

pub struct RoutingInfo<'a> {
    pub identity_key: &'a str,
    pub seats: Option<&'a dyn SeatModels>,
    pub decisions: &'a [RoutingDecision],
    pub execution_traces: &'a [ExecutionTrace],
    pub phase_outcomes: &'a [PhaseOutcome],
    pub phase_scores: &'a [PhaseScore],
    pub artifacts: &'a [RuntimeArtifact],
    /// Absent where model selection is not wired.
    pub roster: Option<&'a RosterView>,
}

const STATES: [&str; 6] = [
    "configured",
    "found",
    "passed",
    "rejected",
    "unmeasured",
    "gone",
];

/// `${value}` of a property that may be missing.
fn printed(value: Option<&str>) -> &str {
    value.unwrap_or("undefined")
}

fn selection_section(view: &RosterView, info: &RoutingInfo<'_>) -> Result<String, AppError> {
    let counts: Vec<String> = STATES
        .iter()
        .map(|state| {
            let held = view.candidates.iter().filter(|c| c.state == *state).count();
            format!("{state} {held}")
        })
        .collect();
    let benched = view
        .candidates
        .iter()
        .filter(|c| c.benched_until.is_some())
        .count();
    let pins = if view.pins.is_empty() {
        "Pins: none in MODEL_PINS".to_owned()
    } else {
        let listed: Vec<String> = view.pins.iter().map(|pin| format!("`{pin}`")).collect();
        format!(
            "Pins: {} (MODEL_PINS; remove the entry to undo)",
            listed.join(", ")
        )
    };
    let mut lines = vec![
        format!("Mode: `{}`", view.mode.as_str()),
        format!(
            "Price ceiling: `${}` per million tokens (from {})",
            number_to_string(view.price_ceiling),
            view.ceiling_from.as_str()
        ),
        pins,
    ];
    let active = match info.seats {
        Some(seats) => seats.get_active_info(info.identity_key)?,
        None => None,
    };
    if let Some(active) = active
        && active.selection_mode.as_deref() == Some("strada-hard-pin")
    {
        lines.push(format!(
            "This chat is pinned to `{}` (model: `{}`); undo with `/model reset`",
            printed(active.provider_name.as_deref()),
            printed(active.model.as_deref())
        ));
    }
    lines.push(format!("Models: {}, benched {benched}", counts.join(", ")));
    Ok(format!("*Model Selection*\n\n{}", lines.join("\n")))
}

fn fixed2(value: f64) -> String {
    to_fixed(value, 2).unwrap_or_default()
}

fn model_part(model: Option<&str>) -> String {
    model
        .filter(|m| !m.is_empty())
        .map_or_else(String::new, |m| format!(" model=`{m}`"))
}

fn decision_line(decision: &RoutingDecision, info: &RoutingInfo<'_>) -> Result<String, AppError> {
    let model = decision_model(
        &decision.provider,
        decision.model.as_deref(),
        decision.identity_key.as_deref(),
        info.seats,
        info.identity_key,
    )?;
    let model_part = model_part(model.as_deref());
    let catalog_signal = decision.catalog_signal.map_or_else(String::new, |signal| {
        format!(
            " freshness=`{}` alignment=`{}`{}",
            fixed2(signal.freshness_score),
            fixed2(signal.alignment_score),
            if signal.stale { " stale=`yes`" } else { "" }
        )
    });
    Ok(format!(
        "`{}` -> `{}`{model_part}{catalog_signal} ({})",
        decision.task.r#type.as_str(),
        decision.provider,
        decision.reason
    ))
}

fn section(title: &str, lines: Vec<JsString>) -> JsString {
    let mut out = JsString::from(format!("*{title}*\n\n").as_str());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str("\n");
        }
        out.push(line);
    }
    out
}

/// `head` + `reason` + `)`.
fn closed(head: &str, reason: &JsString) -> JsString {
    let mut line = JsString::from(head);
    line.push(reason);
    line.push_str(")");
    line
}

/// The markdown of `/routing info`; `None` when there is nothing to show.
pub fn routing_info_text(info: &RoutingInfo<'_>) -> Result<Option<JsString>, AppError> {
    let mut sections: Vec<JsString> = Vec::new();
    if let Some(roster) = info.roster {
        sections.push(JsString::from(selection_section(roster, info)?.as_str()));
    }
    if !info.decisions.is_empty() {
        let mut lines = Vec::new();
        for decision in info.decisions {
            lines.push(JsString::from(decision_line(decision, info)?.as_str()));
        }
        sections.push(section("Recent Routing Decisions", lines));
    }
    if !info.execution_traces.is_empty() {
        let lines = info
            .execution_traces
            .iter()
            .map(|trace| {
                let line = format!(
                    "`{}/{}` -> `{}`{} source=`{}` ({})",
                    trace.phase.as_str(),
                    trace.role.as_str(),
                    trace.provider,
                    model_part(trace.model.as_deref()),
                    trace.source.as_str(),
                    trace.reason
                );
                JsString::from(line.as_str())
            })
            .collect();
        sections.push(section("Recent Runtime Execution", lines));
    }
    if !info.phase_outcomes.is_empty() {
        let lines = info
            .phase_outcomes
            .iter()
            .map(|outcome| {
                let head = format!(
                    "`{}/{}` -> `{}`{} status=`{}` source=`{}` (",
                    outcome.phase.as_str(),
                    outcome.role.as_str(),
                    outcome.provider,
                    model_part(outcome.model.as_deref()),
                    outcome.status.as_str(),
                    outcome.source.as_str(),
                );
                closed(&head, &outcome.reason)
            })
            .collect();
        sections.push(section("Recent Phase Outcomes", lines));
    }
    if !info.phase_scores.is_empty() {
        let lines = info
            .phase_scores
            .iter()
            .map(|entry| {
                let line = format!(
                    "`{}/{}` -> `{}` score=`{}` samples=`{}` verifier=`{}` rollback=`{}` retries=`{}` cost=`{}` repeats=`{}` approved=`{}` continued=`{}` replanned=`{}` failed=`{}`",
                    entry.phase.as_str(),
                    entry.role.as_str(),
                    entry.provider,
                    fixed2(entry.score),
                    number_to_string(entry.sample_size),
                    fixed2(entry.verifier_clean_rate),
                    fixed2(entry.rollback_rate),
                    fixed2(entry.avg_retry_count),
                    number_to_string(round(entry.avg_token_cost)),
                    number_to_string(entry.repeated_failure_count),
                    number_to_string(entry.approved_count),
                    number_to_string(entry.continued_count),
                    number_to_string(entry.replanned_count),
                    number_to_string(entry.failed_count),
                );
                JsString::from(line.as_str())
            })
            .collect();
        sections.push(section("Adaptive Phase Scores", lines));
    }
    if !info.artifacts.is_empty() {
        let lines = info
            .artifacts
            .iter()
            .map(|artifact| {
                let stats = &artifact.stats;
                let scope = match artifact.project_world_fingerprint.as_deref() {
                    Some(fingerprint) if !fingerprint.is_empty() => "project-scoped",
                    _ => "general",
                };
                let samples = stats.shadow_sample_count + stats.active_use_count;
                let head = format!(
                    "`{}` state=`{}` samples=`{}` clean=`{}` retry=`{}` failed=`{}` blocker=`{}` scope=`{scope}` (",
                    artifact.kind.as_str(),
                    artifact.state.as_str(),
                    number_to_string(samples),
                    number_to_string(stats.clean_count),
                    number_to_string(stats.retry_count),
                    number_to_string(stats.failure_count),
                    number_to_string(stats.blocker_count),
                );
                closed(
                    &head,
                    artifact
                        .last_state_reason
                        .as_ref()
                        .unwrap_or(&artifact.description),
                )
            })
            .collect();
        sections.push(section("Runtime Self-Improvement", lines));
    }
    if sections.is_empty() {
        return Ok(None);
    }
    let mut out = JsString::default();
    for (i, part) in sections.iter().enumerate() {
        if i > 0 {
            out.push_str("\n\n");
        }
        out.push(part);
    }
    Ok(Some(out))
}
