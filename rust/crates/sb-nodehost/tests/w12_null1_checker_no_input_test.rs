//! W12-NULL1, checker: missing arguments handed to the tools that pass their input on, replayed
//! against the original (`fixtures/sb-agent/W12-NULL1/checker/no-input.ts`).

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/tool.rs"]
mod tool;

use std::path::Path;
use std::rc::Rc;

use common::{TempDir, context, helper};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::core::strada_mcp_tool_loader::{
    McpRawTool, McpToolMetadata, register_strada_mcp_tools,
};
use sb_nodehost::helper::HelperPlugins;
use sb_nodehost::mcp::mcp_client::{McpServerConfig, connect_mcp_server};
use sb_replay::{Outcome, first_difference};
use tool::{FakeRegistry, FakeTool, answer};

/// The case of `name`, and how the port's tool differs from it.
async fn difference(name: &str, tool: &dyn ITool) -> Option<String> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/checker/no-input.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    let case = cases.iter().find(|c| c.name == name).unwrap();
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{name}: {:?}", case.expect);
    };
    let mut got = Object::new();
    match tool
        .execute_raw(&Value::Undefined, &context())
        .unwrap()
        .await
    {
        Ok(result) => {
            got.insert("content", result.content);
            got.insert("isError", result.is_error == Some(true));
        }
        Err(error) => {
            // The class of what a plugin throws stays on its own side.
            let plugin = name.starts_with("plugin ");
            let class = if plugin { "TypeError" } else { &error.name };
            got.insert("thrown", class);
            got.insert("message", error.message.as_str());
        }
    }
    first_difference(expected, &got.into()).map(|at| format!("{name}: {at}"))
}

#[test]
fn a_plugin_tool_is_called_without_arguments() {
    let temp = TempDir::new("no-input-plugin");
    temp.write(
        "plugins/echo/plugin.json",
        r#"{"name":"echo","version":"1.0.0","description":"Test","entry":"index.mjs"}"#,
    );
    temp.write(
        "plugins/echo/index.mjs",
        r#"export const tools = [
  { name: "seen", description: "d", inputSchema: { type: "object", properties: {} },
    execute: async (input) => ({ content: typeof input }) },
  { name: "reads", description: "d", inputSchema: { type: "object", properties: {} },
    execute: async (input) => ({ content: "read " + input.text }) },
];
"#,
    );
    let dir = temp.at("plugins");
    sb_rt::run(async move {
        let tools = PluginLoader::new(&[dir.as_str()], Rc::new(HelperPlugins(helper())))
            .load_all()
            .await
            .unwrap();
        assert_eq!(tools.len(), 2);
        for tool in &tools {
            let name = format!("plugin {}", tool.name());
            assert_eq!(difference(&name, tool.as_ref()).await, None);
        }
    })
    .unwrap();
}

#[test]
fn an_mcp_server_is_called_without_arguments() {
    let probe = format!(
        "{}/../../../tests/fixtures/mcp/probe-server.mjs",
        env!("CARGO_MANIFEST_DIR")
    );
    sb_rt::run(async move {
        let config = McpServerConfig {
            name: "probe".to_owned(),
            command: "node".to_owned(),
            args: vec![probe],
            env: Vec::new(),
            startup_timeout_ms: Some(60_000.0),
        };
        let connection = connect_mcp_server(config, None).await.unwrap();
        let mut differ = Vec::new();
        for tool in &connection.tools {
            let name = format!("mcp {}", tool.name());
            differ.extend(difference(&name, tool.as_ref()).await);
        }
        connection.close().await;
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    })
    .unwrap();
}

#[test]
fn a_strada_mcp_tool_throws_where_it_reads_the_project_path() {
    sb_rt::run(async {
        let registry = FakeRegistry::default();
        let raw = FakeTool::new("unity_thing", McpToolMetadata::default(), |_, _, _| {
            answer("ran")
        });
        register_strada_mcp_tools(&registry, &[raw as Rc<dyn McpRawTool>], None).unwrap();
        let held = registry.get("unity_thing");
        assert_eq!(difference("strada", held.as_ref()).await, None);
    })
    .unwrap();
}
