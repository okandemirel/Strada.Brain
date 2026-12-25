//! `agents/instinct-retriever.ts`: the learned insights that bear on a task, as lines for the
//! prompt, with the ids of the instincts they came from.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::types::{
    Instinct, InstinctStatus, MS_PER_DAY, PatternMatch, ScopeType,
};
use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, round};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString, template_string};
use sb_records::metrics::metrics_recorder::{MetricsRecorder, Retrieval};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use crate::host::{call, date_now};
use crate::learning::feedback::learned_text::cap_learned_text;
use crate::learning::matching::pattern_matcher::{PatternMatcher, ScopeContext, SimilarOptions};
use crate::learning::storage::learning_storage::{LearningStorage, LearningStorageError};
use crate::text::{as_operand, collapse_spaces, lower, slice_end, trimmed};

/// The longest learned insight rendered into a prompt.
pub const MAX_INSIGHT_CHARS: f64 = 300.0;

/// What retrieving or recording throws.
#[derive(Debug, thiserror::Error)]
pub enum InstinctRetrieverError {
    #[error("{0}")]
    Storage(#[from] LearningStorageError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    #[error("{}", .0.message)]
    Hook(AppError),
}

/// Receives every recorded outcome.
pub type OutcomeHook = Rc<dyn Fn(&str, bool) -> Result<(), AppError>>;

#[derive(Clone, Default)]
pub struct InstinctRetrieverOptions {
    pub scope_context: Option<ScopeContext>,
    /// For cross-session hit counts and outcomes.
    pub storage: Option<LearningStorage>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
    pub on_outcome: Option<OutcomeHook>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InsightResult {
    pub insights: Vec<JsString>,
    pub matched_instinct_ids: Vec<String>,
}

struct Ranked {
    matches: Vec<PatternMatch>,
    candidates_loaded: f64,
    candidates_scanned: f64,
    scope_filtered: f64,
}

/// `InstinctRetriever`. Clones share what it was given.
#[derive(Clone)]
pub struct InstinctRetriever {
    matcher: PatternMatcher,
    options: InstinctRetrieverOptions,
}

impl InstinctRetriever {
    pub fn new(matcher: PatternMatcher, options: InstinctRetrieverOptions) -> Self {
        InstinctRetriever { matcher, options }
    }

    /// The insights for a task and the ids of their instincts, at most `max_insights` (default
    /// 5). The future is `async`: start it.
    pub fn get_insights_for_task(
        &self,
        task_description: JsString,
        max_insights: Option<f64>,
        user_id: Option<String>,
    ) -> impl Future<Output = Result<InsightResult, InstinctRetrieverError>> + 'static {
        let this = self.clone();
        async move {
            let started = date_now();
            let ranked = call(this.clone().find_and_rank(
                task_description,
                max_insights.unwrap_or(5.0),
                user_id,
            ))
            .await?;
            this.render(&ranked, started)
        }
    }

    /// The instincts behind the ranked matches.
    pub fn get_matched_instincts(
        &self,
        task_description: JsString,
        max_instincts: Option<f64>,
        user_id: Option<String>,
    ) -> impl Future<Output = Result<Vec<Instinct>, InstinctRetrieverError>> + 'static {
        let this = self.clone();
        async move {
            let ranked =
                call(this.find_and_rank(task_description, max_instincts.unwrap_or(5.0), user_id))
                    .await?;
            Ok(ranked
                .matches
                .iter()
                .filter_map(|m| m.instinct.clone())
                .collect())
        }
    }

    /// Hands an outcome to the pipeline, if the instinct is stored. The original is `async` and
    /// awaits nothing: the work is done at the call.
    pub fn record_outcome(
        &self,
        instinct_id: &str,
        success: bool,
    ) -> Result<(), InstinctRetrieverError> {
        let Some(storage) = &self.options.storage else {
            return Ok(());
        };
        if storage.get_instinct(instinct_id)?.is_none() {
            return Ok(());
        }
        if let Some(hook) = &self.options.on_outcome {
            hook(instinct_id, success).map_err(InstinctRetrieverError::Hook)?;
        }
        Ok(())
    }

    fn render(
        &self,
        ranked: &Ranked,
        started: f64,
    ) -> Result<InsightResult, InstinctRetrieverError> {
        let mut result = InsightResult::default();
        for found in &ranked.matches {
            // Credit only what was rendered; the ids stay aligned with the insights.
            let Some(insight) = format_insight(found)? else {
                continue;
            };
            result.insights.push(insight);
            let Some(instinct) = &found.instinct else {
                continue;
            };
            result
                .matched_instinct_ids
                .push(instinct.id.as_str().to_owned());
            self.count_cross_session_hit(instinct);
        }

        if let Some(recorder) = &self.options.metrics_recorder {
            recorder.record_retrieval_metrics(Retrieval {
                retrieval_time_ms: date_now() - started,
                candidates_loaded: ranked.candidates_loaded,
                instincts_scanned: ranked.candidates_scanned,
                scope_filtered: ranked.scope_filtered,
                insights_returned: result.insights.len() as f64,
            });
        }
        Ok(result)
    }

    fn count_cross_session_hit(&self, instinct: &Instinct) {
        let (Some(storage), Some(scope)) = (&self.options.storage, &self.options.scope_context)
        else {
            return;
        };
        let Some(session) = scope
            .current_session_id
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        if let (Some(origin), Some(current)) =
            (instinct.origin_boot_count, scope.current_boot_count)
            && origin != current
        {
            // A failure to count never affects retrieval.
            let _ = storage.increment_cross_session_hit_count(instinct.id.as_str(), session);
        }
    }

    async fn find_and_rank(
        self,
        task_description: JsString,
        max_results: f64,
        user_id: Option<String>,
    ) -> Result<Ranked, LearningStorageError> {
        let loaded = Rc::new(Cell::new(0_usize));
        let seen = loaded.clone();
        // The scope context is built at boot; the identity is per turn.
        let scope = self.options.scope_context.clone().map(|mut scope| {
            if let Some(user_id) = user_id.filter(|u| !u.is_empty()) {
                scope.user_id = Some(user_id);
            }
            scope
        });
        let matches = call(self.matcher.find_similar_instincts(
            task_description,
            SimilarOptions {
                min_similarity: Some(0.4),
                max_results: Some(max_results + 10.0),
                query_is_request: true,
                scope,
                on_candidates: Some(Rc::new(move |n| seen.set(n))),
                type_filter: None,
            },
        ))
        .await?;
        let mut ranked = filter_dedup_and_boost(matches, max_results);
        ranked.candidates_loaded = loaded.get() as f64;
        Ok(ranked)
    }
}

/// Same advice, whoever holds it: trigger and action, normalised.
fn rule_key(instinct: Option<&Instinct>) -> JsString {
    let norm = |s: Option<&JsString>| {
        s.map(|s| lower(&collapse_spaces(&trimmed(s))))
            .unwrap_or_default()
    };
    let mut key = norm(instinct.map(|i| &i.trigger_pattern));
    key.push_str("\0");
    // Without an instinct the action is `JSON.stringify("")`.
    let action = match instinct {
        Some(instinct) => norm(Some(&instinct.action)),
        None => "\"\"".into(),
    };
    key.push(&action);
    key
}

/// The advice plus whose it is: one owner's rule is never folded into another's.
fn dedup_key(instinct: Option<&Instinct>) -> JsString {
    let mut key = rule_key(instinct);
    key.push_str("\0");
    if let Some(user_id) = instinct.and_then(|i| i.user_id.as_deref()) {
        key.push_str(user_id);
    }
    key
}

fn scope_priority(found: &PatternMatch) -> u8 {
    match found.instinct.as_ref().and_then(|i| i.scope_type.as_ref()) {
        None => 2,
        Some(ScopeType::User) => 3,
        Some(ScopeType::Project) => 2,
        Some(ScopeType::Global) => 1,
        Some(_) => 0,
    }
}

fn owned(instinct: Option<&Instinct>) -> bool {
    instinct.is_some_and(|i| i.user_id.as_deref().is_some_and(|u| !u.is_empty()))
}

fn filter_dedup_and_boost(matches: Vec<PatternMatch>, max_results: f64) -> Ranked {
    let scanned = matches.len();
    let filtered: Vec<PatternMatch> = matches
        .into_iter()
        .filter(|m| {
            !m.instinct.as_ref().is_some_and(|i| {
                i.status == InstinctStatus::Deprecated || i.status == InstinctStatus::Quarantined
            })
        })
        .collect();
    let kept = filtered.len();

    // Within one rule the narrowest scope wins.
    let mut by_rule: Vec<(JsString, PatternMatch)> = Vec::new();
    for found in filtered {
        let key = dedup_key(found.instinct.as_ref());
        match by_rule.iter_mut().find(|(held, _)| *held == key) {
            Some((_, held)) => {
                if scope_priority(&found) > scope_priority(held) {
                    *held = found;
                }
            }
            None => by_rule.push((key, found)),
        }
    }

    // An owner's own copy of a rule overrides the shared one it narrows.
    let owned_rules: HashSet<JsString> = by_rule
        .iter()
        .filter(|(_, m)| owned(m.instinct.as_ref()))
        .map(|(_, m)| rule_key(m.instinct.as_ref()))
        .collect();
    let mut surviving: Vec<PatternMatch> = by_rule
        .into_iter()
        .map(|(_, m)| m)
        .filter(|m| {
            owned(m.instinct.as_ref()) || !owned_rules.contains(&rule_key(m.instinct.as_ref()))
        })
        .collect();
    let scope_filtered = kept - surviving.len();

    for found in &mut surviving {
        if found
            .instinct
            .as_ref()
            .is_some_and(|i| i.status == InstinctStatus::Permanent)
        {
            found.confidence *= 1.2;
        }
    }
    sb_js::sort_by(&mut surviving, |a, b| b.confidence - a.confidence);
    surviving.truncate(slice_end(max_results, surviving.len()));
    Ranked {
        matches: surviving,
        candidates_loaded: 0.0,
        candidates_scanned: scanned as f64,
        scope_filtered: scope_filtered as f64,
    }
}

/// `${value}`.
fn shown(value: &Value) -> Result<JsString, JsError> {
    Ok(match value {
        Value::String(s) => s.clone(),
        other => template_string(other, &mut DepthGuard::new(1000))?.into(),
    })
}

/// `summarize(output)`: the first 200 of a string or a list; anything else has no `slice`.
fn summarize(output: &Value) -> Result<JsString, JsError> {
    const MAX: usize = 200;
    let not_sliceable = || JsError {
        kind: ErrorKind::TypeError,
        message: "text.slice is not a function".to_owned(),
    };
    let cut = |mut s: JsString| {
        s.push_str("...");
        s
    };
    match output {
        Value::String(s) if s.len() <= MAX => Ok(s.clone()),
        Value::String(s) => Ok(cut(s.slice(0, Some(MAX as i64)))),
        Value::Array(items) if items.len() <= MAX => shown(output),
        Value::Array(items) => {
            let head = items.get(..MAX).unwrap_or_default().to_vec();
            Ok(cut(shown(&Value::Array(head))?))
        }
        Value::Object(o) if as_operand(o.get("length")) <= MAX as f64 => shown(output),
        _ => Err(not_sliceable()),
    }
}

/// The text an action payload stands for. A prose action is its own description.
fn action_text(raw: &JsString) -> Result<JsString, JsError> {
    let parsed = json::parse_js(raw).ok();
    let payload = match &parsed {
        Some(Value::Object(o)) => o.clone(),
        // An array is an object with none of the members.
        Some(Value::Array(_)) => Object::new(),
        _ => return Ok(trimmed(raw)),
    };
    let present = |key: &str| payload.get(key).filter(|v| **v != Value::Null);
    if let Some(description) = present("description") {
        return shown(description);
    }
    let mut out = JsString::from("When using ");
    match present("tool") {
        Some(tool) => out.push(&shown(tool)?),
        None => out.push_str("unknown"),
    }
    out.push_str(": ");
    if let Some(output) = present("output") {
        out.push(&summarize(output)?);
    }
    Ok(out)
}

fn format_insight(found: &PatternMatch) -> Result<Option<JsString>, InstinctRetrieverError> {
    let Some(instinct) = found.instinct.as_ref().filter(|i| !i.action.is_empty()) else {
        return Ok(None);
    };
    // Stored learning gets the injection filter and a fixed length, in that order.
    let filtered = sanitize_prompt_injection(action_text(&instinct.action)?)?;
    let mut insight = cap_learned_text(&filtered, MAX_INSIGHT_CHARS);

    let stats = &instinct.stats;
    // `stats.timesApplied ?? 1`: the count of a row that never had one is read as 0.
    let uncounted = stats.times_applied == 0.0
        && matches!(
            stats.read_from.get("timesApplied"),
            None | Some(Value::Null)
        );
    let applied = if uncounted { 1.0 } else { stats.times_applied };
    let success = if stats.times_applied != 0.0 && !stats.times_applied.is_nan() {
        stats.success_rate * 100.0
    } else {
        0.0
    };
    insight.push_str(&format!(
        " ({}% confidence, {}% success, applied {}x)",
        number_to_string(round(found.confidence * 100.0)),
        number_to_string(round(success)),
        number_to_string(applied)
    ));

    if let Some(boot) = instinct.origin_boot_count {
        let age_days = ((date_now() - instinct.created_at) / MS_PER_DAY).floor();
        insight.push_str(&format!(
            " [boot #{}, {}d ago, used by {} sessions]",
            number_to_string(boot),
            number_to_string(age_days),
            number_to_string(instinct.cross_session_hit_count.unwrap_or(0.0))
        ));
    }
    Ok(Some(insight))
}
