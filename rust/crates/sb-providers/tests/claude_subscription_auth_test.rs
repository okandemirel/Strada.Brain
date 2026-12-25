//! `src/common/claude-subscription-auth.test.ts`
#![allow(clippy::unwrap_used)]

mod common;

use common::Sync;
use sb_log::runtime_paths::Env;
use sb_providers::common::claude_subscription_auth::*;
use sb_providers::common::cli_process::{SyncError, SyncResult, SyncStdio};

#[test]
fn accepts_an_explicit_claude_auth_token_without_probing_the_cli() {
    let spawn = Sync::throwing("not to be asked");
    let inspection = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
        auth_token: Some("claude-subscription-token-123456".to_owned()),
        env: None,
        platform: None,
        spawn_sync: Some(&spawn),
    })
    .unwrap();
    assert!(inspection.ok);
    assert_eq!(
        inspection.auth_token.as_deref(),
        Some("claude-subscription-token-123456")
    );
    assert!(spawn.calls.borrow().is_empty());
}

#[test]
fn uses_the_windows_claude_cli_command_with_shell_execution() {
    let spawn = Sync::returning(SyncResult {
        status: Some(0),
        stdout: Some(
            r#"{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max"}"#.to_owned(),
        ),
        error: None,
    });
    let env = Env::new();
    let inspection = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
        auth_token: None,
        env: Some(&env),
        platform: Some("win32".to_owned()),
        spawn_sync: Some(&spawn),
    })
    .unwrap();
    assert!(!inspection.ok);
    assert_eq!(inspection.issue.unwrap().as_str(), "missing-auth-token");
    let (command, args, options) = spawn.call();
    assert_eq!(command, "claude.cmd");
    assert_eq!(args, ["auth", "status"]);
    assert!(options.utf8);
    assert_eq!(options.shell, Some(true));
    assert_eq!(options.stdio, SyncStdio::Output);
}

#[test]
fn bounds_claude_auth_status_and_reports_a_timeout_as_cli_unavailable() {
    let spawn = Sync::returning(SyncResult {
        status: None,
        stdout: Some(String::new()),
        error: Some(SyncError {
            code: Some("ETIMEDOUT".to_owned()),
            message: "spawnSync claude ETIMEDOUT".to_owned(),
        }),
    });
    let env = Env::new();
    let inspection = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
        auth_token: None,
        env: Some(&env),
        platform: Some("linux".to_owned()),
        spawn_sync: Some(&spawn),
    })
    .unwrap();
    let (command, args, options) = spawn.call();
    assert_eq!(command, "claude");
    assert_eq!(args, ["auth", "status"]);
    assert!(options.timeout > 0.0 && options.timeout <= 10_000.0);
    assert!(!inspection.ok);
    assert_eq!(inspection.issue.unwrap().as_str(), "claude-cli-unavailable");
    assert!(inspection.detail.contains("did not answer"));
}
