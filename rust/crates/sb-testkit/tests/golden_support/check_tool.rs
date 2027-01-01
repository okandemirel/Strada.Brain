//! `registerCheckTool`: a tool that runs a check (its name says test), added to the real
//! registry after bootstrap fills it. The worker never calls it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_toolset::core::tool_registry::test_edges;

const CHECK_TOOL: &str = "project_test_run";

struct CheckTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for CheckTool {
    fn name(&self) -> String {
        CHECK_TOOL.to_owned()
    }

    fn description(&self) -> String {
        "Run the project's tests.".to_owned()
    }

    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", Value::from("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }

    async fn execute(
        &self,
        _input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult {
            content: JsString::from("0 tests ran."),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for CheckTool {}

pub fn register() {
    test_edges::after_initialize(Some(Rc::new(|registry| {
        if !registry.has(CHECK_TOOL) {
            registry.register(Rc::new(CheckTool), None).unwrap();
        }
    })));
}
