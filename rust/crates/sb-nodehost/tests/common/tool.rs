//! A tool as Strada.MCP exports it, and the registry it is registered into.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value, parse};
use sb_nodehost::core::strada_mcp_tool_loader::{
    McpCallContext, McpRawTool, McpThrown, McpToolMetadata, McpToolResult, RegisteredMetadata,
    ToolRegistryLike,
};
use sb_rt::{Task, sleep, start};

pub fn object(json: &str) -> Object {
    let value = parse(json).unwrap();
    let Value::Object(object) = &value else {
        panic!("not an object: {json}");
    };
    object.clone()
}

pub fn done(content: &str) -> McpToolResult {
    McpToolResult {
        content: Value::from(content),
        is_error: None,
        execution_time_ms: None,
        files_affected: None,
    }
}

type Answer = Task<Result<McpToolResult, McpThrown>>;
type Handler = Box<dyn Fn(usize, &Object, &McpCallContext) -> Answer>;

pub struct FakeTool {
    pub name: String,
    pub schema: Object,
    pub metadata: McpToolMetadata,
    /// What every call was given.
    pub calls: RefCell<Vec<(Object, McpCallContext)>>,
    handler: Handler,
}

impl FakeTool {
    /// `handler(n, input, context)` answers the `n`th call, counted from 1.
    pub fn new(
        name: &str,
        metadata: McpToolMetadata,
        handler: impl Fn(usize, &Object, &McpCallContext) -> Answer + 'static,
    ) -> Rc<Self> {
        Self::with_schema(
            name,
            r#"{"type":"object","properties":{}}"#,
            metadata,
            handler,
        )
    }

    pub fn with_schema(
        name: &str,
        schema: &str,
        metadata: McpToolMetadata,
        handler: impl Fn(usize, &Object, &McpCallContext) -> Answer + 'static,
    ) -> Rc<Self> {
        Rc::new(FakeTool {
            name: name.to_owned(),
            schema: object(schema),
            metadata,
            calls: RefCell::default(),
            handler: Box::new(handler),
        })
    }
}

/// An answer of `content`, at once.
pub fn answer(content: &str) -> Answer {
    let task = Task::pending();
    task.settle(Ok(done(content)));
    task
}

/// An answer of `content` after `ms`; never, when `ms` is `None`.
pub fn answer_after(ms: Option<f64>, content: &str) -> Answer {
    let content = content.to_owned();
    match ms {
        None => Task::pending(),
        Some(ms) => start(async move {
            sleep(ms).await;
            Ok(done(&content))
        }),
    }
}

impl McpRawTool for FakeTool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        "test".to_owned()
    }

    fn input_schema(&self) -> Object {
        self.schema.clone()
    }

    fn metadata(&self) -> McpToolMetadata {
        self.metadata.clone()
    }

    fn execute(&self, input: Value, context: McpCallContext) -> Answer {
        let input = input.as_object().cloned().unwrap_or_default();
        let count = self.calls.borrow().len() + 1;
        let answer = (self.handler)(count, &input, &context);
        self.calls.borrow_mut().push((input, context));
        answer
    }
}

#[derive(Default)]
pub struct FakeRegistry {
    /// Names the host already has.
    pub taken: Vec<String>,
    pub registered: RefCell<Vec<(Rc<dyn ITool>, RegisteredMetadata)>>,
}

impl FakeRegistry {
    pub fn get(&self, name: &str) -> Rc<dyn ITool> {
        self.registered
            .borrow()
            .iter()
            .find(|(tool, _)| tool.name() == name)
            .map(|(tool, _)| tool.clone())
            .unwrap()
    }
}

impl ToolRegistryLike for FakeRegistry {
    fn has(&self, name: &str) -> bool {
        self.taken.iter().any(|taken| taken == name)
    }

    fn register(&self, tool: Rc<dyn ITool>, metadata: RegisteredMetadata) {
        self.registered.borrow_mut().push((tool, metadata));
    }
}
