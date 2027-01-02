//! `agents/tools/ask-user.ts`: a clarifying question, asked through the channel when it can.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, supports_interactivity};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::start;

use super::js::{self, fail, join, ok, schema, string_member, to_js_string, trimmed, truthy};

pub struct AskUserTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for AskUserTool {
    fn name(&self) -> String {
        "ask_user".to_owned()
    }

    fn description(&self) -> String {
        "Ask exactly one concise, decision-ready question only when a real external blocker remains and Strada cannot continue internally. Use decision-ready options when possible. Do not use this for broad intake, plan approval, requirement-gathering checklists, or local technical choices such as package selection or refactor path.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"question":{"type":"string","description":"The question to ask the user. Be specific and concise."},"options":{"type":"array","items":{"type":"string"},"description":"Optional multiple-choice options. The user can pick one or write their own answer. Keep to 2-5 options."},"recommended":{"type":"string","description":"Optional: your recommended option (must be one of the options). Helps the user decide."},"context":{"type":"string","description":"Optional: brief context explaining why you are asking this question."}},"required":["question"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let question = trimmed(&string_member(&input, "question", "")?);
        let empty = Value::Array(Vec::new());
        let options = js::member(&input, "options").unwrap_or(&empty);
        let recommended = input.get("recommended");
        let question_context = input.get("context");

        if question.is_empty() {
            return Ok(fail("Error: question is required"));
        }

        // Enforce content limits (security: prevent LLM social engineering)
        let safe_question = question.slice(0, Some(500));
        let safe_options = match options {
            Value::Array(items) => items
                .iter()
                .take(5)
                .map(|o| to_js_string(o).map(|s| s.slice(0, Some(100))))
                .collect::<Result<Vec<JsString>, AppError>>()?,
            Value::String(_) => {
                return Err(js::type_error("options.slice(...).map is not a function"));
            }
            _ => return Err(js::type_error("options.slice is not a function")),
        };
        // `context?.slice(0, 200)`, which an array has too.
        let safe_context = match question_context {
            None | Some(Value::Undefined | Value::Null) => None,
            Some(Value::String(s)) => Some(Value::String(s.slice(0, Some(200)))),
            Some(Value::Array(items)) => {
                Some(Value::Array(items.iter().take(200).cloned().collect()))
            }
            Some(_) => {
                return Err(js::type_error("questionContext?.slice is not a function"));
            }
        };

        // Build the message to show the user
        let mut message = JsString::from("");
        let mut details = None;
        if let Some(said) = &safe_context {
            let text = to_js_string(said)?;
            if truthy(Some(said)) {
                message.push(&text);
                message.push_str("\n\n");
            }
            details = Some(said.clone());
        }
        message.push_str("**");
        message.push(&safe_question);
        message.push_str("**");

        if !safe_options.is_empty() {
            let mut lines = Vec::new();
            for (i, opt) in safe_options.iter().enumerate() {
                let picked =
                    matches!(recommended, Some(Value::String(r)) if !r.is_empty() && r == opt);
                let tag = JsString::from(if picked { " *(recommended)*" } else { "" });
                let number = JsString::from(format!("{}. ", i + 1).as_str());
                lines.push(join(&[&number, opt, &tag]));
            }
            message.push_str("\n\n");
            message.push(&js::join_with(&lines, "\n"));
            message.push_str("\n\nYou can pick an option or write your own answer.");
        }

        // Use the channel's confirmation mechanism if available
        if let Some(channel) = context.channel.clone()
            && supports_interactivity(Some(channel.as_ref())).is_some()
        {
            // For multiple-choice: show options. For open-ended: don't force Yes/No.
            let options = if safe_options.is_empty() {
                vec![JsString::from("Continue"), JsString::from("Cancel")]
            } else {
                safe_options
            };
            let request = ConfirmationRequest {
                chat_id: context.chat_id.unwrap_or_default(),
                user_id: context.user_id,
                question: message,
                options,
                details,
            };
            let response = start(async move {
                match supports_interactivity(Some(channel.as_ref())) {
                    Some(interactive) => interactive.request_confirmation(request).await,
                    None => Ok(JsString::from("")),
                }
            })
            .await?;

            if response == "timeout" {
                return Ok(ok(
                    "User did not respond within the timeout period. Proceed with your best judgment.",
                ));
            }
            return Ok(ok(join(&[&JsString::from("User answered: "), &response])));
        }

        // Fallback: channel doesn't support interactivity
        Ok(ok(
            "Unable to ask user interactively. Proceed with your best judgment based on the context available.",
        ))
    }
}

impl ITool for AskUserTool {}
