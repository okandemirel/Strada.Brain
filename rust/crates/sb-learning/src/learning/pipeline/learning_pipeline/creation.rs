//! Instinct creation: the duplicate gate, the one way a new instinct is stored, and the cap.

use std::future::Future;

use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, ContextCondition, ContextConditionType, Instinct, InstinctStats,
    InstinctStatus, InstinctType, MatchMode, PatternMatch, ScopeType,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_log::{Meta, get_logger_safe};
use sb_rt::learning::run_provenance::{provenance_tags, run_provenance};

use super::facade::{LearningPipeline, Result};
use super::repair::{replace, test};
use crate::host::{call, date_now, random_uuid};
use crate::learning::matching::pattern_matcher::SimilarOptions;
use crate::learning::matching::pattern_matcher::combined_similarity;

/// The parameters of `considerInstinctCreation`.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsiderInstinct {
    pub r#type: InstinctType,
    pub trigger_pattern: JsString,
    pub action: JsString,
    pub tool_name: Option<String>,
    pub context_conditions: Option<Vec<ContextCondition>>,
    pub scope_type: Option<ScopeType>,
    /// Owner of a user-scoped instinct.
    pub user_id: Option<String>,
    pub confidence: Option<f64>,
}

impl ConsiderInstinct {
    pub fn new(
        r#type: InstinctType,
        trigger_pattern: impl Into<JsString>,
        action: impl Into<JsString>,
    ) -> Self {
        ConsiderInstinct {
            r#type,
            trigger_pattern: trigger_pattern.into(),
            action: action.into(),
            tool_name: None,
            context_conditions: None,
            scope_type: None,
            user_id: None,
            confidence: None,
        }
    }
}

/// What `createInstinct` is given.
#[derive(Clone, Debug, PartialEq)]
pub struct NewInstinct {
    pub name: JsString,
    pub r#type: InstinctType,
    pub status: InstinctStatus,
    pub confidence: f64,
    pub trigger_pattern: JsString,
    pub action: JsString,
    pub context_conditions: Vec<ContextCondition>,
    pub scope_type: Option<ScopeType>,
    pub user_id: Option<String>,
}

fn context_id() -> String {
    format!("ctx_{}", random_uuid())
}

/// A context condition that includes what equals `value`.
pub(crate) fn condition(
    r#type: ContextConditionType,
    value: impl Into<JsString>,
) -> ContextCondition {
    ContextCondition {
        id: context_id(),
        r#type,
        value: value.into(),
        r#match: MatchMode::Include,
        weight: None,
        description: None,
        read_from: Object::new(),
    }
}

/// `createInstinctId()`.
fn instinct_id() -> String {
    format!("instinct_{}", random_uuid())
}

impl LearningPipeline {
    /// Creates the instinct unless its trigger says nothing, an instinct already holds this
    /// solution, or the confidence is under the gate. The future is `async`: start it.
    pub fn consider_instinct_creation(
        &self,
        params: ConsiderInstinct,
    ) -> impl Future<Output = Result<Option<Instinct>>> + 'static {
        let pipeline = self.clone();
        async move { pipeline.consider(params).await }
    }

    async fn consider(self, params: ConsiderInstinct) -> Result<Option<Instinct>> {
        if !is_meaningful_trigger(&params.trigger_pattern) {
            return Ok(None);
        }
        // Similar existing instincts, by similarity and not by confidence.
        let similar = call(
            self.inner
                .matcher
                .find_similar_instincts(params.trigger_pattern.clone(), SimilarOptions::default()),
        )
        .await?;
        if let Some(duplicate) = find_duplicate_of_existing(&similar, &params) {
            // Learned again: the existing rule is current, so it must not age out of
            // retrieval while it keeps refusing its own re-creation.
            self.inner
                .storage
                .touch_instinct(duplicate.id.as_str(), None)?;
            return Ok(None);
        }

        // Without a given confidence a new instinct starts at the cap.
        let initial = params
            .confidence
            .unwrap_or(CONFIDENCE_THRESHOLDS::MAX_INITIAL);
        if initial < self.inner.config.min_confidence_for_creation {
            return Ok(None);
        }

        // The id, then the name and the conditions, in the order the original draws them.
        let id = instinct_id();
        let name = generate_instinct_name(&params.r#type, params.tool_name.as_deref());
        let context_conditions = params
            .context_conditions
            .unwrap_or_else(|| generate_context_conditions(params.tool_name.as_deref()));
        let instinct = self.store_new_instinct(
            id,
            NewInstinct {
                name,
                r#type: params.r#type,
                status: InstinctStatus::Proposed,
                confidence: initial,
                trigger_pattern: params.trigger_pattern,
                action: params.action,
                context_conditions,
                scope_type: params.scope_type,
                user_id: params.user_id.clone().filter(|u| !u.is_empty()),
            },
            params.user_id.as_deref(),
        )?;
        Ok(Some(instinct))
    }

    pub fn create_instinct(&self, params: NewInstinct) -> Result<Instinct> {
        let user_id = params.user_id.clone();
        self.store_new_instinct(instinct_id(), params, user_id.as_deref())
    }

    /// Stores the instinct row and its scope row with type and owner, then what follows every
    /// creation.
    fn store_new_instinct(
        &self,
        id: String,
        params: NewInstinct,
        scope_user_id: Option<&str>,
    ) -> Result<Instinct> {
        let scope_type = params.scope_type.unwrap_or(ScopeType::Project);
        let instinct = Instinct {
            id,
            name: params.name,
            r#type: params.r#type,
            status: params.status,
            confidence: params.confidence,
            trigger_pattern: params.trigger_pattern,
            action: params.action,
            context_conditions: params.context_conditions,
            stats: InstinctStats::default(),
            created_at: date_now(),
            updated_at: date_now(),
            evolved_to: None,
            source_trajectory_ids: Vec::new(),
            // Which run learned this.
            tags: provenance_tags(&[]).into_iter().map(Into::into).collect(),
            embedding: None,
            bayesian_alpha: None,
            bayesian_beta: None,
            cooling_started_at: None,
            cooling_failures: None,
            origin_session_id: origin_session_id(),
            origin_boot_count: None,
            cross_session_hit_count: None,
            migrated_at: None,
            factor_recency: None,
            factor_consistency: None,
            factor_scope_breadth: None,
            factor_user_validation: None,
            factor_cross_session: None,
            trust_level: None,
            seed: None,
            scope_type: Some(scope_type.clone()),
            user_id: params.user_id,
        };

        self.inner.storage.create_instinct(&instinct, None)?;
        if let Some(project_path) = self.project_path() {
            self.inner.storage.add_instinct_scope_v2(
                instinct.id.as_str(),
                &project_path,
                Some(scope_type.as_str()),
                scope_user_id,
            )?;
        }
        self.check_scope_promotion(&instinct);
        self.enqueue_embedding(&instinct);
        self.enforce_max_instincts_safely(instinct.id.as_str());
        self.note_high_confidence_instinct(&instinct)?;
        Ok(instinct)
    }

    pub(super) fn enqueue_embedding(&self, instinct: &Instinct) {
        if let Some(queue) = &self.inner.embedding_queue {
            let mut text = instinct.trigger_pattern.clone();
            text.push_str(" ");
            text.push(&instinct.action);
            queue.enqueue(instinct.id.as_str(), text);
        }
    }

    /// The creation paths' eviction pass: a storage error is logged and the next creation
    /// retries, and the new instinct is kept.
    fn enforce_max_instincts_safely(&self, keep_id: &str) {
        if let Err(error) = self.evict_over_cap(keep_id) {
            let mut meta = Meta::new();
            meta.insert("error", error.to_string());
            let _ = get_logger_safe().warn(
                "maxInstincts eviction failed; the next creation retries",
                Some(meta),
            );
        }
    }

    /// Evicts lowest-confidence rows until the store is within `maxInstincts`: deprecated,
    /// then proposed, then active. Permanent and evolved rows are never evicted.
    fn evict_over_cap(&self, keep_id: &str) -> Result<()> {
        let max = self.inner.config.max_instincts;
        let storage = &self.inner.storage;
        let count = storage.count_instincts()?;
        if count <= max {
            return Ok(());
        }
        let overflow = count - max;

        let mut remaining = overflow;
        let mut by_status = Object::new();
        for status in ["deprecated", "proposed", "active"] {
            if remaining <= 0.0 {
                break;
            }
            let before = storage.count_instincts()?;
            storage.delete_lowest_confidence_instincts(status, remaining, Some(keep_id))?;
            let deleted = before - storage.count_instincts()?;
            if deleted > 0.0 {
                by_status.insert(JsString::from(status), Value::Number(deleted));
            }
            remaining -= deleted;
        }

        if remaining > 0.0 {
            let mut meta = Meta::new();
            meta.insert("maxInstincts", max);
            meta.insert("countBefore", count);
            meta.insert("evicted", overflow - remaining);
            meta.insert("evictedByStatus", Value::Object(by_status));
            meta.insert("remainingOverCap", remaining);
            let _ = get_logger_safe().warn(
                "maxInstincts cap could not be enforced: only permanent/evolved rows remain over the cap",
                Some(meta),
            );
        }
        Ok(())
    }
}

/// Whether a rule already holds this solution: trigger and action both match, the owner is the
/// same, and the rule is in use.
fn find_duplicate_of_existing<'a>(
    similar: &'a [PatternMatch],
    params: &ConsiderInstinct,
) -> Option<&'a Instinct> {
    similar.iter().find_map(|m| {
        let instinct = m.instinct.as_ref()?;
        // Raw similarity, not the confidence-weighted score.
        if m.relevance <= CONFIDENCE_THRESHOLDS::SIMILAR {
            return None;
        }
        if matches!(
            instinct.status,
            InstinctStatus::Deprecated | InstinctStatus::Evolved | InstinctStatus::Quarantined
        ) {
            return None;
        }
        if instinct.user_id != params.user_id {
            return None;
        }
        // Only "above the bar" matters here, so the edit distance may stop there.
        let action_score = combined_similarity(
            &instinct.action,
            &params.action,
            CONFIDENCE_THRESHOLDS::SIMILAR,
        );
        if action_score <= CONFIDENCE_THRESHOLDS::SIMILAR {
            return None;
        }
        Some(instinct)
    })
}

/// A trigger worth remembering names a condition, not a fragment of output.
pub(super) fn is_meaningful_trigger(trigger: &JsString) -> bool {
    let s = sb_js::trim_units(trigger.units());
    if s.len() < 12 {
        return false;
    }
    if test(s, r#"^"[\w.]+"\s*:"#, "")
        || test(s, r"^[\w.]+\s*:\s*\d+\s*,?\s*$", "")
        || test(s, r"^\s*\d+\s*\|", "")
    {
        return false;
    }
    let letters = s
        .iter()
        .filter(|u| u8::try_from(**u).is_ok_and(|b| b.is_ascii_alphabetic()))
        .count();
    letters as f64 / s.len() as f64 >= 0.5
}

/// The lines of an output that name a failure, each once, cut at 500.
pub(super) fn extract_trigger_pattern(output: &JsString) -> JsString {
    let mut seen: Vec<Vec<u16>> = Vec::new();
    let mut known = std::collections::HashSet::new();
    for line in output.units().split(|u| *u == u16::from(b'\n')) {
        let stripped = replace(line, r"^\s*\d+\s*\|\s?", "", "");
        let line = sb_js::trim_units(&stripped);
        if !test(
            line,
            r"\b(error|failed|exception|cannot|missing|invalid)\b",
            "i",
        ) || test(line, r#"^"[\w.]+"\s*:"#, "")
            || test(line, r"^[\w.]+\s*:\s*\d+\s*,?\s*$", "")
        {
            continue;
        }
        if known.insert(line.to_vec()) {
            seen.push(line.to_vec());
        }
    }
    JsString::from_units(seen.join(&u16::from(b' '))).slice(0, Some(500))
}

/// The trigger of a taught or corrected rule: names, strings and numbers blanked, cut at 500.
pub(super) fn sanitize_pattern(message: &JsString) -> JsString {
    let text = replace(message.units(), r"'[^']+'", "g", "'%NAME%'");
    let text = replace(&text, r#""[^"]+""#, "g", "\"%NAME%\"");
    let text = replace(&text, r"\d+", "g", "%NUM%");
    JsString::from_units(text).slice(0, Some(500))
}

fn generate_instinct_name(r#type: &InstinctType, tool_name: Option<&str>) -> JsString {
    format!(
        "{}:{}:{}",
        r#type.as_str().replacen('_', "-", 1),
        tool_name.unwrap_or("general"),
        number_to_string(date_now())
    )
    .into()
}

fn generate_context_conditions(tool_name: Option<&str>) -> Vec<ContextCondition> {
    tool_name
        .filter(|t| !t.is_empty())
        .map(|t| condition(ContextConditionType::ToolName, t))
        .into_iter()
        .collect()
}

/// The run that learned an instinct; outside a run nothing is recorded.
fn origin_session_id() -> Option<String> {
    run_provenance()
        .and_then(|p| p.run_id)
        .filter(|id| !id.is_empty())
}
