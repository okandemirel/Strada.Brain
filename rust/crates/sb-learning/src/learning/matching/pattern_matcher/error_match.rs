//! `findInstinctsForError`: instincts that match an error.

use sb_contracts::learning::types::{
    ContextCondition, ContextConditionType, Instinct, InstinctStatus, MatchMode, MatchType,
    PatternMatch, PatternMatchInput,
};
use sb_js::json::Value;
use sb_js::number::round;
use sb_js::{DepthGuard, JsString, template_string};

use super::PatternMatcher;
use super::similarity::string_similarity;
use crate::learning::storage::learning_storage::{
    InstinctFilter, LearningStorageError, Visibility,
};
use crate::text::{collapse_spaces, includes, is, lower, slice_end, trimmed};

/// What an error match is worth, as a fraction of the matched rule's confidence.
#[allow(non_snake_case)]
pub mod ERROR_MATCH_FACTOR {
    pub const ERROR_CODE: f64 = 0.95;
    pub const EXACT: f64 = 0.9;
    pub const FUZZY: f64 = 0.8;
    pub const CONTEXTUAL: f64 = 0.6;
}

const FUZZY_THRESHOLD: f64 = 0.7;
const CONTEXTUAL_THRESHOLD: f64 = 0.5;

/// A further test a match must pass.
pub type Admit<'a> = Box<dyn FnMut(&PatternMatch) -> bool + 'a>;

#[derive(Default)]
pub struct ErrorMatchOptions<'a> {
    /// Default 0.3.
    pub min_confidence: Option<f64>,
    /// Applied before `max_results`.
    pub admit: Option<Admit<'a>>,
    /// Default 10.
    pub max_results: Option<f64>,
    /// Default active and proposed.
    pub status_filter: Option<Vec<InstinctStatus>>,
    /// Whose error this is.
    pub user_id: Option<String>,
}

struct Score {
    r#type: MatchType,
    confidence: f64,
    relevance: f64,
    field: Option<&'static str>,
}

impl PatternMatcher {
    /// Instincts that match an error, best first.
    pub fn find_instincts_for_error(
        &self,
        input: &PatternMatchInput,
        mut options: ErrorMatchOptions<'_>,
    ) -> Result<Vec<PatternMatch>, LearningStorageError> {
        let min_confidence = options.min_confidence.unwrap_or(0.3);
        let max_results = options.max_results.unwrap_or(10.0);
        let statuses = options
            .status_filter
            .take()
            .unwrap_or_else(|| vec![InstinctStatus::Active, InstinctStatus::Proposed]);

        // Matching here is lexical only, so the vectors are not read.
        let candidates: Vec<Instinct> = self
            .storage
            .get_instincts(&InstinctFilter {
                visible_to: Some(Visibility {
                    user_id: options.user_id.take(),
                }),
                with_embedding: Some(false),
                ..Default::default()
            })?
            .into_iter()
            .filter(|i| statuses.contains(&i.status))
            .collect();

        let mut matches = Vec::new();
        // The message is the whole tool output: normalize it once, not per candidate.
        let normalized = input
            .error_message
            .as_ref()
            .filter(|m| !m.is_empty())
            .map(normalize);

        for instinct in candidates {
            let found = match_instinct(instinct, input, normalized.as_ref())?;
            if found.confidence >= min_confidence
                && options.admit.as_mut().is_none_or(|admit| admit(&found))
            {
                matches.push(found);
            }
        }

        sb_js::sort_by(&mut matches, |a, b| {
            let score_a = a.confidence * 0.7 + a.relevance * 0.3;
            let score_b = b.confidence * 0.7 + b.relevance * 0.3;
            score_b - score_a
        });
        matches.truncate(slice_end(max_results, matches.len()));
        Ok(matches)
    }
}

fn match_instinct(
    instinct: Instinct,
    input: &PatternMatchInput,
    normalized_message: Option<&JsString>,
) -> Result<PatternMatch, LearningStorageError> {
    let mut scores: Vec<Score> = Vec::new();

    if let Some(code) = input.error_code.as_deref().filter(|c| !c.is_empty())
        && matches_error_code(&instinct, code)
    {
        scores.push(Score {
            r#type: MatchType::ErrorCode,
            confidence: ERROR_MATCH_FACTOR::ERROR_CODE * instinct.confidence,
            relevance: 1.0,
            field: Some("errorCode"),
        });
    }

    if let Some(message) = normalized_message
        && matches_message(&instinct, message)
    {
        scores.push(Score {
            r#type: MatchType::Exact,
            confidence: ERROR_MATCH_FACTOR::EXACT * instinct.confidence,
            relevance: 0.95,
            field: Some("errorMessage"),
        });
    }

    if let Some(message) = input.error_message.as_ref().filter(|m| !m.is_empty()) {
        let similarity = string_similarity(&instinct.trigger_pattern, message, FUZZY_THRESHOLD);
        if similarity >= FUZZY_THRESHOLD {
            scores.push(Score {
                r#type: MatchType::Fuzzy,
                confidence: similarity * ERROR_MATCH_FACTOR::FUZZY * instinct.confidence,
                relevance: similarity,
                field: Some("errorMessage"),
            });
        }
    }

    let context_score = context_score(&instinct, input)?;
    if context_score >= CONTEXTUAL_THRESHOLD {
        scores.push(Score {
            r#type: MatchType::Contextual,
            confidence: context_score * ERROR_MATCH_FACTOR::CONTEXTUAL * instinct.confidence,
            relevance: context_score,
            field: Some("context"),
        });
    }

    // The first of the highest confidences.
    let best = scores
        .into_iter()
        .reduce(|best, current| {
            if current.confidence > best.confidence {
                current
            } else {
                best
            }
        })
        .unwrap_or(Score {
            r#type: MatchType::Contextual,
            confidence: 0.0,
            relevance: 0.0,
            field: None,
        });

    let fields: Vec<String> = best.field.into_iter().map(str::to_owned).collect();
    Ok(PatternMatch {
        id: instinct.id.as_str().to_owned(),
        r#type: best.r#type,
        confidence: best.confidence,
        relevance: best.relevance,
        match_reason: match_reason(best.r#type, &fields).into(),
        matched_fields: fields,
        priority: round(best.confidence * 100.0),
        instinct: Some(instinct),
        error_pattern: None,
    })
}

fn matches_error_code(instinct: &Instinct, code: &str) -> bool {
    includes(&instinct.trigger_pattern, &code.into())
        || instinct.context_conditions.iter().any(|c| {
            c.r#type == ContextConditionType::ErrorCode && lower(&c.value) == lower(&code.into())
        })
}

fn matches_message(instinct: &Instinct, normalized_message: &JsString) -> bool {
    let pattern = normalize(&instinct.trigger_pattern);
    includes(normalized_message, &pattern) || includes(&pattern, normalized_message)
}

fn context_score(
    instinct: &Instinct,
    input: &PatternMatchInput,
) -> Result<f64, LearningStorageError> {
    let mut score = 0.0;
    let mut conditions = 0.0;
    let present = |v: &Option<String>| v.as_deref().filter(|s| !s.is_empty()).map(JsString::from);
    let mut add = |condition: &ContextCondition, value: &JsString, up: f64, down: f64| {
        if matches_condition(value, &condition.value) {
            score += if condition.r#match == MatchMode::Include {
                up
            } else {
                down
            };
        }
    };

    for condition in &instinct.context_conditions {
        conditions += 1.0;
        match condition.r#type {
            ContextConditionType::ToolName => {
                if let Some(tool) = present(&input.tool_name) {
                    add(condition, &tool, 1.0, -0.5);
                }
            }
            ContextConditionType::FileType => {
                if let Some(path) = input.file_path.as_deref().filter(|p| !p.is_empty()) {
                    let ext = path.rsplit('.').next().unwrap_or_default();
                    add(condition, &ext.into(), 1.0, -0.5);
                }
            }
            ContextConditionType::ErrorCode => {
                if let Some(code) = present(&input.error_code) {
                    add(condition, &code, 1.0, -0.5);
                }
            }
            ContextConditionType::Custom => {
                if let Some(context) = &input.context {
                    // `String(input.context["custom"] ?? "")`.
                    let value = match context.get("custom") {
                        None | Some(Value::Null) => JsString::new(),
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => template_string(other, &mut DepthGuard::new(1000))?.into(),
                    };
                    add(condition, &value, 0.5, -0.25);
                }
            }
            _ => {}
        }
    }

    Ok(if conditions > 0.0 {
        (score / conditions).max(0.0)
    } else {
        0.5
    })
}

fn matches_condition(value: &JsString, pattern: &JsString) -> bool {
    if is(pattern, "any") || is(pattern, "*") {
        return true;
    }
    let (value, pattern) = (lower(value), lower(pattern));
    includes(&value, &pattern) || includes(&pattern, &value)
}

fn normalize(text: &JsString) -> JsString {
    let collapsed = collapse_spaces(&lower(text));
    let unquoted: Vec<u16> = collapsed
        .units()
        .iter()
        .copied()
        .filter(|u| *u != u16::from(b'\'') && *u != u16::from(b'"'))
        .collect();
    trimmed(&JsString::from_units(unquoted))
}

fn match_reason(r#type: MatchType, fields: &[String]) -> String {
    let fields = fields.join(", ");
    match r#type {
        MatchType::Exact => format!("Exact match on {fields}"),
        MatchType::Fuzzy => format!("Fuzzy match on {fields}"),
        MatchType::Contextual => format!("Contextual match on {fields}"),
        MatchType::ErrorCode => format!("Error code match on {fields}"),
        MatchType::Semantic => format!("Match on {fields}"),
    }
}
