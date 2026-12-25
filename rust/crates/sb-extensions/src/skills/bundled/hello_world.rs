//! `skills/bundled/hello-world`: a minimal echo tool.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::Object;

use super::common::{concat, ok, string_input, tool_declaration};

struct Echo;

#[async_trait::async_trait(?Send)]
impl IToolBase for Echo {
    tool_declaration!(
        "echo",
        "Echo back the provided message (test skill).",
        r#"{"type":"object","properties":{"message":{"type":"string","description":"The message to echo back"}},"required":["message"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let message = string_input(&input, "message");
        Ok(ok(concat(&[&JsString::from("Echo: "), &message])))
    }
}

impl ITool for Echo {}

pub fn tools() -> Vec<Rc<dyn ITool>> {
    vec![Rc::new(Echo)]
}
