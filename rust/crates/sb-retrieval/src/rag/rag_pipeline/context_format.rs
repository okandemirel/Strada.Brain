//! The results as a block of the prompt, within a token budget.

use sb_contracts::AppError;
use sb_contracts::rag::types::{
    ChunkBody, ContextBudget, FormattedContext, SearchResult, TruncationStrategy, is_code_chunk,
};
use sb_js::JsString;
use sb_js::number::{number_to_string, to_fixed};

use super::RAGPipeline;
use crate::rag::chunk_json::length_of;
use crate::rag::docs::chunk_members::member_text;

pub(super) const DEFAULT_MAX_TOKENS: f64 = 4000.0;

/// `text.slice(0, end)` for an `end` that may be any number.
pub(crate) fn cut(text: &JsString, end: f64) -> JsString {
    // NaN is zero; an infinity clamps to the ends.
    text.slice(0, Some(end as i64))
}

fn truncated(result: &SearchResult, end: f64) -> SearchResult {
    let mut copy = result.clone();
    copy.chunk.base.content = cut(&copy.chunk.base.content, end);
    copy
}

/// One result as a heading and a fenced block.
fn section(result: &SearchResult) -> Result<JsString, AppError> {
    let chunk = &result.chunk;
    let code = match &chunk.body {
        ChunkBody::Code(code) if is_code_chunk(chunk) => Some(code),
        _ => None,
    };
    let file = member_text(chunk, "filePath", || chunk.base.file_path.clone());
    let location = match code {
        Some(code) => {
            let start = member_text(chunk, "startLine", || number_to_string(code.start_line));
            let end = member_text(chunk, "endLine", || number_to_string(code.end_line));
            format!("{file}:{start}-{end}")
        }
        None => file,
    };
    let score = to_fixed(result.final_score, 3).map_err(|e| AppError::new(e.message))?;
    let mut out = JsString::from("### ");
    out.push_str(&member_text(chunk, "kind", || {
        chunk.kind().as_str().to_owned()
    }));
    if let Some(symbol) = code
        .and_then(|c| c.symbol.as_ref())
        .filter(|s| !s.is_empty())
    {
        out.push_str(" · ");
        out.push(symbol);
    }
    out.push_str(&format!(" ({location}) [score: {score}]\n```csharp\n"));
    out.push(&chunk.base.content);
    out.push_str("\n```");
    Ok(out)
}

impl RAGPipeline {
    /// What was shown is what fit: the text, the results it holds as rendered, and those the
    /// budget left out.
    pub(super) fn spans(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<FormattedContext, AppError> {
        if results.is_empty() {
            return Ok(FormattedContext {
                text: JsString::new(),
                included: Vec::new(),
                dropped: Vec::new(),
            });
        }

        let max_tokens = budget.map_or_else(|| self.context_max_tokens(), |b| b.max_tokens);
        let strategy = budget.map_or(TruncationStrategy::DropLowest, |b| b.truncation_strategy);
        let char_budget = max_tokens * 4.0;

        let mut included = Vec::new();
        let mut shown = 0;
        let mut used = 0.0;

        if strategy == TruncationStrategy::DropLowest {
            // In order, best first, until one does not fit.
            for result in results {
                let length = length_of(&result.chunk, "content")?;
                if used + length > char_budget {
                    break;
                }
                included.push(result.clone());
                used += length;
            }
            shown = included.len();
            // At least one: the top result, cut to the budget.
            if included.is_empty()
                && char_budget > 0.0
                && let Some(top) = results.first()
            {
                included.push(truncated(top, char_budget));
                shown = 1;
            }
        } else {
            // All of them, the last one cut.
            for result in results {
                let remaining = char_budget - used;
                if remaining <= 0.0 {
                    break;
                }
                let length = length_of(&result.chunk, "content")?;
                shown += 1;
                if length <= remaining {
                    included.push(result.clone());
                    used += length;
                } else {
                    included.push(truncated(result, remaining));
                    break;
                }
            }
        }

        let mut text = JsString::new();
        for (i, result) in included.iter().enumerate() {
            if i > 0 {
                text.push_str("\n\n");
            }
            text.push(&section(result)?);
        }

        Ok(FormattedContext {
            text,
            included,
            dropped: results.get(shown..).unwrap_or_default().to_vec(),
        })
    }
}
