//! `agents/tools/show-plan.ts`: a plan made explicit for Strada's internal review.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::js::{self, fail, ok, schema, string_member, to_js_string, trimmed, truthy};

pub struct ShowPlanTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for ShowPlanTool {
    fn name(&self) -> String {
        "show_plan".to_owned()
    }

    fn description(&self) -> String {
        "Expose your current execution-ready plan so Strada can review it internally. Do not use this to wait for user approval unless the user explicitly asked to review a plan first. Use it when the plan itself needs to be made explicit inside the orchestration loop.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"summary":{"type":"string","description":"One-sentence summary of what you are about to do."},"steps":{"type":"array","items":{"type":"string"},"description":"Ordered list of steps you plan to take."},"reasoning":{"type":"string","description":"Optional: brief explanation of why you chose this approach."}},"required":["summary","steps"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let summary = trimmed(&string_member(&input, "summary", "")?);
        let empty = Value::Array(Vec::new());
        let steps = js::member(&input, "steps").unwrap_or(&empty);
        let reasoning = input.get("reasoning");

        let none = match steps {
            Value::Array(items) => items.is_empty(),
            Value::String(s) => s.is_empty(),
            Value::Object(o) => matches!(o.get("length"), Some(Value::Number(n)) if *n == 0.0),
            _ => false,
        };
        if summary.is_empty() || none {
            return Ok(fail("Error: summary and steps are required"));
        }

        // Build plan display
        let Value::Array(steps) = steps else {
            return Err(js::type_error("steps.map is not a function"));
        };
        let mut plan = JsString::from("**Plan: ");
        plan.push(&summary);
        plan.push_str("**\n\n");
        for (i, step) in steps.iter().enumerate() {
            if i > 0 {
                plan.push_str("\n");
            }
            plan.push_str(&format!("{}. ", i + 1));
            plan.push(&to_js_string(step)?);
        }

        if truthy(reasoning)
            && let Some(reasoning) = reasoning
        {
            plan.push_str("\n\n*Reasoning: ");
            plan.push(&to_js_string(reasoning)?);
            plan.push_str("*");
        }

        let plural = if steps.len() == 1 { "" } else { "s" };
        plan.push_str(&format!(
            "\n\nPlan surfaced for Strada's internal review ({} step{plural}). Proceed without waiting for user approval unless a real external blocker remains.",
            steps.len()
        ));
        Ok(ok(plan))
    }
}

impl ITool for ShowPlanTool {}
