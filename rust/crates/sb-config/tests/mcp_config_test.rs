//! `src/config/mcp-config.test.ts`: MCP server configuration loading.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use sb_config::config::config_types::types::integrations::McpServerConfigEntry;
use support::Project;

fn load_with(p: &Project, contents: Option<&str>) -> Vec<McpServerConfigEntry> {
    let path = p.path("mcp.json");
    if let Some(contents) = contents {
        fs::write(&path, contents).unwrap();
    }
    p.load(&[("MCP_CONFIG_PATH", &path)]).mcp_servers.clone()
}

fn servers(contents: &str) -> Vec<McpServerConfigEntry> {
    load_with(&Project::new(), Some(contents))
}

fn names(servers: &[McpServerConfigEntry]) -> Vec<String> {
    servers.iter().map(|s| s.name.to_string_lossy()).collect()
}

fn switches(servers: &[McpServerConfigEntry]) -> Vec<(String, bool)> {
    names(servers)
        .into_iter()
        .zip(servers.iter().map(|s| s.enabled))
        .collect()
}

#[test]
fn reads_the_object_form_other_mcp_hosts_write() {
    let read = servers(r#"{"mcpServers":{"files":{"command":"node","args":["server.js"]}}}"#);
    assert_eq!(names(&read), ["files"]);
    assert_eq!(read[0].command.to_string_lossy(), "node");
    assert_eq!(read[0].args.len(), 1);
    assert_eq!(read[0].args[0].to_string_lossy(), "server.js");
}

#[test]
fn reads_a_bare_array() {
    assert_eq!(
        names(&servers(r#"[{"name":"git","command":"mcp-git"}]"#)),
        ["git"]
    );
}

#[test]
fn applies_defaults_so_a_minimal_entry_is_usable() {
    let read = servers(r#"[{"name":"min","command":"x"}]"#);
    assert!(read[0].args.is_empty());
    assert!(read[0].env.is_empty());
    assert!(read[0].enabled);
    assert_eq!(read[0].startup_timeout_ms, 30_000.0);
}

#[test]
fn keeps_a_servers_own_credentials() {
    let read = servers(r#"[{"name":"api","command":"x","env":{"API_TOKEN":"t"}}]"#);
    let env: Vec<(String, String)> = read[0]
        .env
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.to_string_lossy()))
        .collect();
    assert_eq!(env, [("API_TOKEN".to_owned(), "t".to_owned())]);
}

#[test]
fn ignores_a_malformed_file_rather_than_refusing_to_start() {
    assert!(servers("{ this is not json").is_empty());
}

#[test]
fn ignores_a_file_with_an_unrecognised_shape() {
    assert!(servers(r#"{"servers":"wrong key"}"#).is_empty());
}

#[test]
fn returns_nothing_when_no_config_file_exists() {
    assert!(load_with(&Project::new(), None).is_empty());
}

#[test]
fn reads_a_json_boolean_enabled_rather_than_dropping_the_server() {
    let read = servers(
        r#"[{"name":"on","command":"x","enabled":true},
            {"name":"off","command":"y","enabled":false},
            {"name":"legacy","command":"z","enabled":"false"}]"#,
    );
    assert_eq!(
        switches(&read),
        [
            ("on".to_owned(), true),
            ("off".to_owned(), false),
            ("legacy".to_owned(), false)
        ]
    );
}

#[test]
fn keeps_a_server_another_host_marked_disabled_true_off() {
    let read = servers(
        r#"{"mcpServers":{
            "github":{"command":"npx","env":{"GITHUB_TOKEN":"t"},"disabled":true},
            "files":{"command":"mcp-files","disabled":false},
            "both":{"command":"x","enabled":true,"disabled":true}}}"#,
    );
    assert_eq!(
        switches(&read),
        [
            ("github".to_owned(), false),
            ("files".to_owned(), true),
            ("both".to_owned(), false)
        ]
    );
}

#[test]
fn says_why_it_skipped_an_entry() {
    let p = Project::new();
    let contents = r#"[{"name":"bad","command":"x","enabled":"maybe"}]"#;
    assert!(load_with(&p, Some(contents)).is_empty());
    let said = p.said();
    assert!(said.contains("\"bad\""), "{said}");
    assert!(said.contains("skipping it"), "{said}");
    assert!(said.contains("enabled: expected a boolean"), "{said}");
}

const SERVER: &str = r#"[{"name":"files","command":"mcp-files"}]"#;

fn under_home(folder: &str) -> Vec<String> {
    let p = Project::new();
    let home = p.path("app-home");
    fs::create_dir_all(format!("{home}{folder}")).unwrap();
    fs::write(format!("{home}{folder}/mcp.json"), SERVER).unwrap();
    names(&p.load(&[("STRADA_HOME", &home)]).mcp_servers)
}

#[test]
fn reads_mcp_json_from_the_app_home_that_strada_home_names() {
    assert_eq!(under_home(""), ["files"]);
}

#[test]
fn still_reads_a_file_left_at_the_old_strada_home_strada_location() {
    assert_eq!(under_home("/.strada"), ["files"]);
}
