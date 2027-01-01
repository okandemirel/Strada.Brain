//! Counterparts of the cases of `src/mcp/mcp-client.test.ts`, against the same probe server in a
//! real child process.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_nodehost::mcp::mcp_client::{
    McpConnection, McpServerConfig, connect_mcp_server, connect_mcp_servers, namespaced_tool_name,
    namespaced_tool_names,
};
use std::rc::Rc;

fn fixture() -> String {
    format!(
        "{}/../../../tests/fixtures/mcp/probe-server.mjs",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn context() -> ToolContext {
    ToolContext {
        project_path: "/tmp".to_owned(),
        working_directory: "/tmp".to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}

fn server_config(name: &str) -> McpServerConfig {
    McpServerConfig {
        name: name.to_owned(),
        command: "node".to_owned(),
        args: vec![fixture()],
        env: Vec::new(),
        startup_timeout_ms: Some(20_000.0),
    }
}

fn missing(name: &str) -> McpServerConfig {
    McpServerConfig {
        name: name.to_owned(),
        command: "definitely-not-a-real-binary-xyz".to_owned(),
        args: Vec::new(),
        env: Vec::new(),
        startup_timeout_ms: Some(5_000.0),
    }
}

fn tool<'a>(connection: &'a McpConnection, suffix: &str) -> &'a Rc<dyn ITool> {
    connection
        .tools
        .iter()
        .find(|t| t.name().ends_with(suffix))
        .unwrap()
}

async fn call(connection: &McpConnection, suffix: &str, input: Object) -> ToolExecutionResult {
    tool(connection, suffix)
        .execute(input, context())
        .await
        .unwrap()
}

/// Runs one case against a connected probe server, and closes it.
fn with_probe(config: McpServerConfig, case: impl AsyncFnOnce(&McpConnection) + 'static) {
    sb_rt::run(async move {
        let connection = connect_mcp_server(config, None).await.unwrap();
        case(&connection).await;
        connection.close().await;
    })
    .unwrap();
}

fn text(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

fn provider_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[test]
fn namespaces_per_server_so_two_servers_cannot_shadow_each_other() {
    assert_eq!(
        namespaced_tool_name("files", "search"),
        "mcp__files__search"
    );
    assert_ne!(
        namespaced_tool_name("git", "search"),
        namespaced_tool_name("files", "search")
    );
}

#[test]
fn produces_a_name_providers_will_accept_as_a_function_name() {
    assert!(provider_name(&namespaced_tool_name(
        "@scope/my server",
        "do.thing"
    )));
}

#[test]
fn stays_within_the_64_character_provider_limit_and_unique() {
    let server = "company-internal-tools";
    let a = namespaced_tool_name(server, "synchronize_repository_metadata_now");
    let b = namespaced_tool_name(server, "synchronize_repository_metadata_later");
    for name in [&a, &b] {
        assert!(provider_name(name) && sb_js::len16(name) <= 64);
    }
    assert_ne!(a, b);
    assert!(a.starts_with("mcp__company-internal-tools__synchronize"));
    assert_eq!(
        namespaced_tool_name("files", "search"),
        "mcp__files__search"
    );
}

#[test]
fn keeps_two_tools_whose_names_sanitize_alike_apart() {
    let tools = ["a.b", "a_b", "c"].map(str::to_owned);
    let names = namespaced_tool_names("srv", &tools);
    assert_eq!(names[0], "mcp__srv__a_b");
    assert_ne!(names[1], names[0]);
    assert!(provider_name(&names[1]) && sb_js::len16(&names[1]) <= 64);
    assert_eq!(names[2], "mcp__srv__c");
}

#[test]
fn discovers_the_server_s_tools_over_the_protocol() {
    with_probe(server_config("probe"), async |connection| {
        let mut names: Vec<String> = connection.tools.iter().map(|t| t.name()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "mcp__probe__boom",
                "mcp__probe__echo",
                "mcp__probe__image_only",
                "mcp__probe__report_env",
            ]
        );
        let echo = tool(connection, "__echo");
        assert_eq!(echo.description(), "Echoes its input");
        assert_eq!(
            echo.input_schema().get("type"),
            Some(&Value::from("object"))
        );
    });
}

#[test]
fn calls_a_tool_and_returns_its_text() {
    with_probe(server_config("probe"), async |connection| {
        let mut input = Object::new();
        input.insert("text", Value::from("hello"));
        let result = call(connection, "__echo", input).await;
        assert_eq!(text(&result), "echo: hello");
        assert_eq!(result.is_error, None);
    });
}

// The parent's variables cannot be set from a test without `unsafe`; the probe runs in a child
// test process that has the canary.
#[test]
fn does_not_hand_the_parent_s_secrets_to_the_server_process() {
    if std::env::var_os("CANARY_MCP_SECRET").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "does_not_hand_the_parent_s_secrets_to_the_server_process",
            ])
            .env("CANARY_MCP_SECRET", "must-not-leak")
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    with_probe(server_config("probe"), async |connection| {
        let result = call(connection, "__report_env", Object::new()).await;
        assert_eq!(text(&result), "clean");
    });
}

#[test]
fn passes_a_server_s_own_configured_env_through() {
    let mut config = server_config("probe");
    config.env = vec![("CANARY_EXPLICIT".to_owned(), "yes".to_owned())];
    with_probe(config, async |connection| {
        let result = call(connection, "__report_env", Object::new()).await;
        assert_eq!(text(&result), "LEAKED:CANARY_EXPLICIT");
    });
}

#[test]
fn surfaces_a_tool_level_failure_as_an_error_result() {
    with_probe(server_config("probe"), async |connection| {
        let result = call(connection, "__boom", Object::new()).await;
        assert_eq!(result.is_error, Some(true));
        assert_eq!(text(&result), "deliberate failure");
    });
}

#[test]
fn summarises_non_text_content_instead_of_returning_nothing() {
    with_probe(server_config("probe"), async |connection| {
        let result = call(connection, "__image_only", Object::new()).await;
        assert_eq!(text(&result), "[image image/png]");
    });
}

#[test]
fn fails_rather_than_hanging_when_the_server_never_starts() {
    sb_rt::run(async {
        let failed = connect_mcp_server(missing("missing"), None).await;
        // On Windows the SDK starts `cmd.exe` for a command it does not find, so the start
        // succeeds and the connection closes, here as in the original.
        let expected = if cfg!(windows) {
            "MCP error -32000: Connection closed"
        } else {
            "spawn definitely-not-a-real-binary-xyz ENOENT"
        };
        assert_eq!(failed.err().map(|e| e.0), Some(expected.to_owned()));
    })
    .unwrap();
}

#[test]
fn keeps_the_working_servers_when_one_is_unreachable() {
    sb_rt::run(async {
        let connections =
            connect_mcp_servers(vec![server_config("good"), missing("broken")], None).await;
        let names: Vec<&str> = connections.iter().map(|c| c.server_name.as_str()).collect();
        assert_eq!(names, ["good"]);
        assert!(!connections[0].tools.is_empty());
        for connection in &connections {
            connection.close().await;
        }
    })
    .unwrap();
}

/// A copy of the machine's `node` under another name, on a `PATH` of its own.
#[cfg(windows)]
#[test]
fn a_server_is_looked_for_as_node_looks_for_it() {
    let said = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(said.stdout).unwrap();
    let dir = sb_replay::TempDir::new().unwrap();
    std::fs::copy(node.trim(), dir.join("sb-probe.com")).unwrap();
    std::fs::write(dir.join("sb-text.exe"), "no program").unwrap();
    let with = |command: &str| McpServerConfig {
        command: command.to_owned(),
        env: vec![("PATH".to_owned(), dir.path())],
        ..server_config("probe")
    };
    let (probe, broken) = (with("sb-probe"), with("sb-text"));
    // What Node throws of a file that is no program names no file.
    let script = "try { require('child_process').spawn(process.argv[1]) } \
                  catch (e) { process.stdout.write(e.message) }";
    let theirs = std::process::Command::new("node")
        .args(["-e", script, &dir.join("sb-text.exe")])
        .output()
        .unwrap();
    let theirs = String::from_utf8(theirs.stdout).unwrap();
    assert!(theirs.starts_with("spawn "), "{theirs}");
    sb_rt::run(async move {
        let connection = connect_mcp_server(probe, None).await.unwrap();
        assert!(!connection.tools.is_empty());
        connection.close().await;
        let failed = connect_mcp_server(broken, None).await;
        assert_eq!(failed.err().map(|e| e.0), Some(theirs));
    })
    .unwrap();
}
