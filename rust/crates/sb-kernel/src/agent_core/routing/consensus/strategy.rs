//! The two ways a second provider looks at an answer: reviewing it, and doing the task again.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, ConsensusUsageEntry, OriginalOutput, OriginalToolCall,
    TaskClassification,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_js::number::number_to_string;
use sb_rt::start;

use super::reviewer::{Reviewer, Spent};
use super::verdict::{parse_approval, verdict_schema};

pub(crate) struct Review {
    pub original_output: OriginalOutput,
    pub original_provider: String,
    pub review_provider: Rc<dyn IAIProvider>,
    pub prompt: JsString,
    pub task: TaskClassification,
}

pub(crate) fn tool_calls(output: &OriginalOutput) -> &[OriginalToolCall] {
    output.tool_calls.as_deref().unwrap_or_default()
}

fn usages(spent: &Spent) -> Option<Vec<ConsensusUsageEntry>> {
    let spent = spent.borrow();
    (!spent.is_empty()).then(|| spent.clone())
}

/// The lines joined with `\n`.
fn lines(parts: &[&[&JsString]]) -> JsString {
    let mut text = JsString::new();
    for (i, line) in parts.iter().enumerate() {
        if i > 0 {
            text.push_str("\n");
        }
        for part in *line {
            text.push(part);
        }
    }
    text
}

fn js(text: &str) -> JsString {
    JsString::from(text)
}

/// Ask the second provider whether the answer is correct.
pub(crate) async fn review_strategy(
    reviewer: Reviewer,
    params: Rc<Review>,
    spent: Spent,
) -> Result<ConsensusResult, AppError> {
    let output = &params.original_output;
    let calls = tool_calls(output);
    let output_description = if calls.is_empty() {
        output
            .text
            .as_ref()
            .map_or_else(|| js("(empty response)"), |text| text.slice(0, Some(1000)))
    } else {
        let mut described = js("Tool calls: ");
        for (i, call) in calls.iter().enumerate() {
            // `JSON.stringify(undefined)` is no text, and the original slices it.
            if call.input == Value::Undefined {
                return Err(AppError::new(
                    "Cannot read properties of undefined (reading 'slice')",
                ));
            }
            let input = stringify(&call.input).map_err(|error| AppError::new(error.message))?;
            if i > 0 {
                described.push_str(", ");
            }
            described.push_str(&call.name);
            described.push_str("(");
            described.push(&js(&input).slice(0, Some(200)));
            described.push_str(")");
        }
        if let Some(text) = output.text.as_ref().filter(|text| !text.is_empty()) {
            described.push_str("\nReasoning: ");
            described.push(&text.slice(0, Some(500)));
        }
        described
    };

    let task = params.prompt.slice(0, Some(500));
    let kind = js(&format!(
        "Task type: {}, Criticality: {}",
        params.task.r#type, params.task.criticality
    ));
    let review_prompt = lines(&[
        &[&js("Review the following agent action for correctness.")],
        &[],
        &[&js("Original task: "), &task],
        &[&kind],
        &[],
        &[&js("Agent's proposed action:")],
        &[&output_description],
        &[],
        &[&js(
            r#"Respond with exactly: {"approved": true, "reasoning": "..."} or {"approved": false, "reasoning": "..."}"#,
        )],
    ]);

    let response = start(reviewer.chat_with_timeout(
        params.review_provider.clone(),
        js("You are a code review agent. Evaluate the proposed action for correctness and safety."),
        review_prompt,
        Some(verdict_schema()),
        spent.clone(),
    ))
    .await?;

    Ok(ConsensusResult {
        agreed: parse_approval(&response.text),
        strategy: ConsensusStrategy::Review,
        original_provider: params.original_provider.clone(),
        review_provider: Some(params.review_provider.name()),
        reasoning: Some(response.text.slice(0, Some(500))),
        usages: usages(&spent),
        unanswered: None,
    })
}

/// The same prompt to a different provider, and the two answers compared.
pub(crate) async fn re_execute_strategy(
    reviewer: Reviewer,
    params: Rc<Review>,
    spent: Spent,
) -> Result<ConsensusResult, AppError> {
    let response = start(reviewer.clone().chat_with_timeout(
        params.review_provider.clone(),
        js("You are a helpful AI assistant."),
        params.prompt.clone(),
        None,
        spent.clone(),
    ))
    .await?;

    let original = tool_calls(&params.original_output);
    let second = &response.tool_calls;
    let result = |agreed, reasoning| ConsensusResult {
        agreed,
        strategy: ConsensusStrategy::ReExecute,
        original_provider: params.original_provider.clone(),
        review_provider: Some(params.review_provider.name()),
        reasoning: Some(reasoning),
        usages: usages(&spent),
        unanswered: None,
    };

    if original.is_empty() != second.is_empty() {
        return Ok(result(
            false,
            js("Providers disagree on approach (tools vs text)"),
        ));
    }

    // Both use tools: compare the names.
    if !original.is_empty() {
        let mut first_names: Vec<&str> = Vec::new();
        for call in original {
            if !first_names.contains(&call.name.as_str()) {
                first_names.push(&call.name);
            }
        }
        let second_names: std::collections::HashSet<&str> =
            second.iter().map(|call| call.name.as_str()).collect();
        let overlap = first_names
            .iter()
            .filter(|name| second_names.contains(*name))
            .count();
        let total = first_names.len() + second_names.len() - overlap;
        let agreement = overlap as f64 / total as f64;
        return Ok(result(
            agreement >= 0.5,
            js(&format!(
                "Tool agreement: {}% ({overlap}/{total} tools overlap)",
                number_to_string(sb_js::number::round(agreement * 100.0))
            )),
        ));
    }

    // Both are text: the reviewer compares them.
    let shown = |text: Option<&JsString>| {
        text.map_or_else(|| js("(empty)"), |text| text.slice(0, Some(500)))
    };
    let task = params.prompt.slice(0, Some(300));
    let comparison_prompt = lines(&[
        &[&js(
            "Compare these two responses to the same task. Do they agree on the approach?",
        )],
        &[],
        &[&js("Task: "), &task],
        &[],
        &[
            &js("Response A: "),
            &shown(params.original_output.text.as_ref()),
        ],
        &[&js("Response B: "), &shown(Some(&response.text))],
        &[],
        &[&js(
            r#"Respond with exactly: {"agreed": true, "reasoning": "..."} or {"agreed": false, "reasoning": "..."}"#,
        )],
    ]);

    let comparison = start(reviewer.chat_with_timeout(
        params.review_provider.clone(),
        js("You compare AI responses for agreement."),
        comparison_prompt,
        Some(verdict_schema()),
        spent.clone(),
    ))
    .await?;

    // Both reviewer calls are spend.
    Ok(result(
        parse_approval(&comparison.text),
        comparison.text.slice(0, Some(500)),
    ))
}
