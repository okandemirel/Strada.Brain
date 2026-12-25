//! A run's verdict on the artifacts it used: statistics, promotion, rejection and retirement.

use std::collections::HashSet;

use sb_contracts::learning::types::{
    ArtifactEvaluationVerdict, RuntimeArtifact, RuntimeArtifactEvaluationRecord,
    RuntimeArtifactState, RuntimeArtifactStats,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};

use super::super::RuntimeArtifactManager;
use crate::host::date_now;
use crate::learning::storage::learning_storage::LearningStorageError;
use crate::text::{as_operand, is};

const PROMOTION_MIN_SAMPLES: f64 = 5.0;
const PROMOTION_MIN_CLEAN_RATE: f64 = 0.8;
const REJECTION_HARMFUL_THRESHOLD: f64 = 3.0;
const RETIREMENT_WINDOW: usize = 10;
const RETIREMENT_MIN_CLEAN_RATE: f64 = 0.6;
const RETIREMENT_RETRY_THRESHOLD: usize = 4;

/// `"clean" | "retry" | "failure"`.
pub type Verdict = ArtifactEvaluationVerdict;

#[derive(Clone, Debug)]
pub struct RuntimeArtifactEvaluationInput {
    pub artifact_ids: Vec<String>,
    /// Those whose guidance the run was actually shown.
    pub exposed_artifact_ids: Vec<String>,
    /// Instincts presented to the run.
    pub presented_instinct_ids: Vec<String>,
    pub identity_key: Option<String>,
    pub verdict: Verdict,
    pub blocker: bool,
    pub reason: JsString,
    pub failure_fingerprint: Option<JsString>,
}

fn trimmed_set(ids: &[String]) -> HashSet<&str> {
    ids.iter()
        .map(|id| sb_js::trim(id))
        .filter(|id| !id.is_empty())
        .collect()
}

/// What `{}` answers for a name of `Object.prototype` it does not hold itself, as text.
fn inherited(name: &JsString) -> Option<String> {
    const METHODS: [&str; 10] = [
        "__defineGetter__",
        "__defineSetter__",
        "__lookupGetter__",
        "__lookupSetter__",
        "hasOwnProperty",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toLocaleString",
        "toString",
        "valueOf",
    ];
    let function = if is(name, "constructor") {
        "Object"
    } else {
        METHODS.into_iter().find(|method| is(name, method))?
    };
    Some(format!("function {function}() {{ [native code] }}"))
}

/// `(counts[fingerprint] ?? 0) + 1`.
fn bump(counts: &mut Object, fingerprint: &JsString) {
    // `counts["__proto__"] = n` sets nothing.
    if is(fingerprint, "__proto__") {
        return;
    }
    let next = match counts.get(fingerprint.clone()) {
        Some(Value::String(s)) => {
            let mut joined = s.clone();
            joined.push_str(&number_to_string(1.0));
            Value::String(joined)
        }
        None => match inherited(fingerprint) {
            Some(function) => Value::String(format!("{function}1").into()),
            None => Value::Number(1.0),
        },
        Some(Value::Null) => Value::Number(1.0),
        other => Value::Number(as_operand(other) + 1.0),
    };
    counts.insert(fingerprint.clone(), next);
}

struct Observed<'a> {
    state: &'a RuntimeArtifactState,
    exposed: bool,
    input: &'a RuntimeArtifactEvaluationInput,
    timestamp: f64,
}

fn update_stats(stats: &RuntimeArtifactStats, seen: &Observed<'_>) -> RuntimeArtifactStats {
    let input = seen.input;
    let fingerprint = input.failure_fingerprint.as_ref();
    let mut regressions = stats.regression_fingerprints.clone();
    if let Some(fingerprint) = fingerprint.filter(|f| !f.is_empty())
        && input.verdict != Verdict::Clean
    {
        bump(&mut regressions, fingerprint);
    }

    let mut recent = stats.recent_evaluations.clone();
    recent.push(RuntimeArtifactEvaluationRecord {
        verdict: input.verdict.clone(),
        blocker: input.blocker,
        timestamp: seen.timestamp,
        read_from: Object::new(),
    });
    let older = recent.len().saturating_sub(RETIREMENT_WINDOW);
    recent.drain(..older);

    let shadow = *seen.state == RuntimeArtifactState::Shadow;
    let sample = seen.exposed && shadow;
    let one = |yes: bool| if yes { 1.0 } else { 0.0 };
    let clean = input.verdict == Verdict::Clean;
    let failure = input.verdict == Verdict::Failure;

    RuntimeArtifactStats {
        shadow_sample_count: stats.shadow_sample_count + one(shadow),
        exposure_count: Some(stats.exposure_count.unwrap_or(0.0) + one(sample)),
        exposed_clean_count: Some(stats.exposed_clean_count.unwrap_or(0.0) + one(sample && clean)),
        active_use_count: stats.active_use_count + one(*seen.state == RuntimeArtifactState::Active),
        clean_count: stats.clean_count + one(clean),
        retry_count: stats.retry_count + one(input.verdict == Verdict::Retry),
        failure_count: stats.failure_count + one(failure),
        blocker_count: stats.blocker_count + one(input.blocker),
        harmful_count: stats.harmful_count + one(failure || input.blocker),
        last_verdict: Some(input.verdict.clone()),
        last_evaluated_at: Some(seen.timestamp),
        last_failure_fingerprint: fingerprint
            .cloned()
            .or_else(|| stats.last_failure_fingerprint.clone()),
        recent_evaluations: recent,
        regression_fingerprints: regressions,
        read_from: Object::new(),
    }
}

fn percent(rate: f64) -> String {
    to_fixed(rate * 100.0, 0).unwrap_or_default()
}

/// The state the artifact goes to, and why, when the verdict moves it.
fn judge(
    artifact: &RuntimeArtifact,
    stats: &RuntimeArtifactStats,
    input: &RuntimeArtifactEvaluationInput,
) -> Option<(RuntimeArtifactState, String)> {
    if artifact.state == RuntimeArtifactState::Shadow {
        let exposures = stats.exposure_count.unwrap_or(0.0);
        let clean_rate = if exposures > 0.0 {
            stats.exposed_clean_count.unwrap_or(0.0) / exposures
        } else {
            0.0
        };
        let repeated = stats
            .regression_fingerprints
            .iter()
            .any(|(_, v)| as_operand(Some(v)) > 1.0);
        let blocker_repeated = input
            .failure_fingerprint
            .as_ref()
            .filter(|f| input.blocker && !f.is_empty())
            .filter(|f| {
                let held = stats.regression_fingerprints.get((*f).clone());
                held.is_some_and(|v| as_operand(Some(v)) > 1.0)
            });
        if stats.harmful_count >= REJECTION_HARMFUL_THRESHOLD || blocker_repeated.is_some() {
            let reason = match blocker_repeated {
                Some(f) => format!(
                    "Rejected after repeated blocker fingerprint: {}",
                    f.to_string_lossy()
                ),
                None => format!(
                    "Rejected after {} harmful shadow outcomes.",
                    number_to_string(stats.harmful_count)
                ),
            };
            return Some((RuntimeArtifactState::Rejected, reason));
        }
        if exposures >= PROMOTION_MIN_SAMPLES
            && clean_rate >= PROMOTION_MIN_CLEAN_RATE
            && stats.blocker_count == 0.0
            && !repeated
        {
            return Some((
                RuntimeArtifactState::Active,
                format!(
                    "Promoted after {} shadow runs that were shown the guidance, with {}% clean rate.",
                    number_to_string(exposures),
                    percent(clean_rate)
                ),
            ));
        }
    } else if artifact.state == RuntimeArtifactState::Active {
        let recent = &stats.recent_evaluations;
        let recent = recent
            .get(recent.len().saturating_sub(RETIREMENT_WINDOW)..)
            .unwrap_or_default();
        let clean = recent
            .iter()
            .filter(|r| r.verdict == Verdict::Clean)
            .count();
        let clean_rate = if recent.is_empty() {
            1.0
        } else {
            clean as f64 / recent.len() as f64
        };
        let retries = recent
            .iter()
            .filter(|r| r.verdict == Verdict::Retry || r.blocker)
            .count();
        let fell = recent.len() >= RETIREMENT_WINDOW && clean_rate < RETIREMENT_MIN_CLEAN_RATE;
        if fell || retries >= RETIREMENT_RETRY_THRESHOLD {
            let reason = if fell {
                format!(
                    "Retired after clean rate fell to {}% over the last {} uses.",
                    percent(clean_rate),
                    recent.len()
                )
            } else {
                "Retired after repeated verifier-triggered replans tied to the artifact.".to_owned()
            };
            return Some((RuntimeArtifactState::Retired, reason));
        }
    }
    None
}

impl RuntimeArtifactManager {
    pub fn record_evaluation(
        &self,
        input: &RuntimeArtifactEvaluationInput,
    ) -> Result<Vec<RuntimeArtifact>, LearningStorageError> {
        let mut updated = Vec::new();
        let now = date_now();
        let exposed_ids = trimmed_set(&input.exposed_artifact_ids);
        let presented = trimmed_set(&input.presented_instinct_ids);

        for artifact_id in &input.artifact_ids {
            let Some(artifact) = self.repository.get(artifact_id)? else {
                continue;
            };
            // Exposure, not coincidence: the run was shown it, directly or through the instinct
            // it came from.
            let exposed = exposed_ids.contains(artifact.id.as_str())
                || artifact
                    .source_instinct_ids
                    .iter()
                    .any(|id| presented.contains(id.as_str()));
            let stats = update_stats(
                &artifact.stats,
                &Observed {
                    state: &artifact.state,
                    exposed,
                    input,
                    timestamp: now,
                },
            );
            let moved = judge(&artifact, &stats, input);
            let mut next = RuntimeArtifact {
                stats,
                last_state_reason: Some(input.reason.clone()),
                updated_at: now,
                ..artifact
            };
            if let Some((state, reason)) = moved {
                next.last_state_reason = Some(reason.into());
                match state {
                    RuntimeArtifactState::Active => next.promoted_at = Some(now),
                    RuntimeArtifactState::Rejected => next.rejected_at = Some(now),
                    _ => next.retired_at = Some(now),
                }
                // What a later re-materialization has to exceed.
                if state != RuntimeArtifactState::Active {
                    let ids: Vec<String> = next
                        .source_instinct_ids
                        .iter()
                        .map(|id| id.as_str().to_owned())
                        .collect();
                    next.source_evidence_at_close = Some(self.repository.evidence_counts(&ids)?);
                }
                next.state = state;
            }
            self.repository.save(&next)?;
            updated.push(next);

            if let Some(identity) = input.identity_key.as_deref().filter(|k| !k.is_empty()) {
                self.activity.record(identity, artifact_id);
            }
        }

        Ok(updated)
    }
}
