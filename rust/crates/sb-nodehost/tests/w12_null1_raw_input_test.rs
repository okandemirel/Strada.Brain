//! W12-NULL1: `null`, a list or a scalar handed to a tool that passes the input on, replayed
//! against the original's plugin loader, MCP client (over the repository's probe server) and
//! Strada.MCP adapter (`fixtures/sb-agent/W12-NULL1/tools.ts`).

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/strada.rs"]
mod strada;
#[path = "common/tool.rs"]
mod tool;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::{TempDir, context, helper};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value, stringify};
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::core::strada_mcp_tool_loader::{
    McpCallContext, McpRawTool, McpThrown, McpToolMetadata, McpToolResult,
    register_strada_mcp_tools,
};
use sb_nodehost::helper::HelperPlugins;
use sb_nodehost::mcp::mcp_client::{McpServerConfig, connect_mcp_server};
use sb_replay::{Case, Outcome};
use sb_rt::Task;
use tool::{FakeRegistry, done};

fn cases(op: &str) -> Vec<Case> {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W12-NULL1/tools.json");
    sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == op)
        .collect()
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

fn expected(case: &Case) -> &Value {
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{}: {:?}", case.name, case.expect);
    };
    expected
}

/// What the original's call came to: an answer, or what it threw.
async fn call(tool: &Rc<dyn ITool>, input: &Value) -> (String, bool, bool) {
    let answered = match tool.execute_raw(input, &context()) {
        Some(answer) => answer.await,
        None => panic!("{} does not take {input:?}", tool.name()),
    };
    match answered {
        Ok(result) => (
            result.content.to_string_lossy(),
            result.is_error == Some(true),
            false,
        ),
        Err(error) => (error.message, false, true),
    }
}

fn check(differ: &mut Vec<String>, case: &Case, got: (String, bool, bool)) {
    let expected = expected(case);
    let want = match text(expected, "message") {
        Some(message) => (message, false, true),
        None => (
            text(expected, "content").unwrap(),
            expected.get("isError") == Some(&Value::Bool(true)),
            false,
        ),
    };
    if got != want {
        differ.push(format!("{}: {want:?} / {got:?}", case.name));
    }
}

fn run(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(case).unwrap();
}

#[test]
fn a_plugin_tool_is_handed_the_value_itself() {
    let temp = TempDir::new("null-plugin");
    let code = cases("plugin-code");
    let code = expected(&code[0]).as_str().unwrap().to_string_lossy();
    temp.write(
        "plugins/echo/plugin.json",
        r#"{"name":"echo","version":"1.0.0","description":"Test","entry":"index.mjs"}"#,
    );
    temp.write("plugins/echo/index.mjs", &code);
    let dir = temp.at("plugins");
    run(async move {
        let tools = PluginLoader::new(&[dir.as_str()], Rc::new(HelperPlugins(helper())))
            .load_all()
            .await
            .unwrap();
        let cases = cases("plugin");
        assert_eq!(cases.len(), 12);
        let mut differ = Vec::new();
        for case in &cases {
            let name = text(&case.input, "tool").unwrap();
            let tool = tools.iter().find(|t| t.name() == name).unwrap();
            let got = call(tool, case.input.get("input").unwrap()).await;
            check(&mut differ, case, got);
        }
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    });
}

#[test]
fn an_mcp_server_is_sent_the_value_and_its_refusal_comes_back() {
    let probe = format!(
        "{}/../../../tests/fixtures/mcp/probe-server.mjs",
        env!("CARGO_MANIFEST_DIR")
    );
    run(async move {
        let connection = connect_mcp_server(
            McpServerConfig {
                name: "probe".to_owned(),
                command: "node".to_owned(),
                args: vec![probe],
                env: Vec::new(),
                startup_timeout_ms: Some(60_000.0),
            },
            None,
        )
        .await
        .unwrap();
        let cases = cases("mcp");
        assert_eq!(cases.len(), 24);
        let mut differ = Vec::new();
        for case in &cases {
            let name = text(&case.input, "tool").unwrap();
            let tool = connection.tools.iter().find(|t| t.name() == name).unwrap();
            let got = call(tool, case.input.get("input").unwrap()).await;
            check(&mut differ, case, got);
        }
        connection.close().await;
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    });
}

/// The tool of the recording: it answers what it was given. The first call of one that `hangs`
/// never returns.
struct Seen {
    requires_bridge: bool,
    hangs: bool,
    given: RefCell<Vec<Value>>,
}

impl McpRawTool for Seen {
    fn name(&self) -> String {
        "unity_thing".to_owned()
    }

    fn description(&self) -> String {
        "d".to_owned()
    }

    fn input_schema(&self) -> Object {
        tool::object(
            r#"{"type":"object","properties":{"projectPath":{"type":"string"},"count":{"type":"number"}}}"#,
        )
    }

    fn metadata(&self) -> McpToolMetadata {
        McpToolMetadata {
            requires_bridge: Some(self.requires_bridge),
            timeout_ms: Value::Number(60_000.0),
            required_bridge_methods: self
                .requires_bridge
                .then(|| vec!["editor.thing".to_owned()]),
            ..McpToolMetadata::default()
        }
    }

    fn execute(
        &self,
        input: Value,
        _context: McpCallContext,
    ) -> Task<Result<McpToolResult, McpThrown>> {
        let said = format!("ran {}", stringify(&input).unwrap());
        self.given.borrow_mut().push(input);
        let task = Task::pending();
        if !self.hangs || self.given.borrow().len() > 1 {
            task.settle(Ok(done(&said)));
        }
        task
    }
}

fn seen(requires_bridge: bool, hangs: bool) -> Rc<Seen> {
    Rc::new(Seen {
        requires_bridge,
        hangs,
        given: RefCell::default(),
    })
}

#[test]
fn a_strada_mcp_tool_refuses_null_after_the_bridge_and_passes_the_rest_on() {
    run(async {
        let cases = cases("strada");
        let mut differ = Vec::new();
        let mut bare = 0;
        for case in &cases {
            // The runtime of the recording is a stand-in; without one the calls are the same.
            let world = text(&case.input, "world").unwrap();
            if world != "bare" {
                continue;
            }
            bare += 1;
            let raw = seen(false, false);
            let registry = FakeRegistry::default();
            register_strada_mcp_tools(&registry, &[raw.clone() as Rc<dyn McpRawTool>], None)
                .unwrap();
            let input = case.input.get("input").unwrap();
            let got = call(&registry.get("unity_thing"), input).await;
            check(&mut differ, case, got);
            let given = expected(case).get("given").unwrap().as_array().unwrap();
            assert_eq!(raw.given.borrow().as_slice(), &given[..], "{}", case.name);
        }
        assert_eq!(bare, 6);
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    });
}

/// The bridge and orphaned-call refusals come before the input is read.
#[test]
fn the_refusals_of_a_strada_mcp_tool_come_before_the_read() {
    run(async {
        let manager: Rc<dyn sb_nodehost::core::strada_mcp_tool_loader::BridgeManager> =
            Rc::new(strada::FakeManager {
                connected: false.into(),
                client: Rc::new(strada::FakeClient(RefCell::default())),
            });
        let runtime = strada::runtime_over("/tmp/harbor", false, None, Some(manager));
        let raw = seen(true, false);
        let registry = FakeRegistry::default();
        register_strada_mcp_tools(
            &registry,
            &[raw.clone() as Rc<dyn McpRawTool>],
            Some(&runtime),
        )
        .unwrap();
        let (content, is_error, thrown) = call(&registry.get("unity_thing"), &Value::Null).await;
        assert!(content.starts_with("Unity bridge unavailable"), "{content}");
        assert!(is_error && !thrown);
        assert!(raw.given.borrow().is_empty());

        sb_rt::use_virtual_time();
        let raw = seen(false, true);
        let registry = FakeRegistry::default();
        register_strada_mcp_tools(&registry, &[raw.clone() as Rc<dyn McpRawTool>], None).unwrap();
        let held = registry.get("unity_thing");
        // It times out and stays out.
        held.execute(Object::new(), context()).await.unwrap();
        let (content, is_error, thrown) = call(&held, &Value::Null).await;
        assert!(
            content.starts_with("The previous 'unity_thing' call"),
            "{content}"
        );
        assert!(is_error && !thrown);
        assert_eq!(raw.given.borrow().len(), 1);
    });
}
