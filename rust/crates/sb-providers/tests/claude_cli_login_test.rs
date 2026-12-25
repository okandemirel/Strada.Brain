//! `src/common/claude-cli-login.test.ts`
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::{Spawn, Sync, isolated};
use sb_providers::common::claude_cli_login::*;
use sb_rt::sleep;

fn login(
    spawn: &Rc<Spawn>,
    grace_ms: Option<f64>,
    now_ms: f64,
    platform: &str,
) -> sb_rt::Task<ClaudeLoginStart> {
    start_claude_login(StartClaudeLoginOptions {
        spawn: Some(spawn.clone()),
        is_available: Some(Box::new(|| true)),
        grace_ms,
        now_ms: Some(now_ms),
        platform: Some(platform.to_owned()),
    })
}

#[test]
fn returns_true_when_claude_version_exits_0() {
    let spawn = Sync::exiting(0);
    assert!(is_claude_cli_available(&spawn, "darwin"));
    let (command, args, _) = spawn.call();
    assert_eq!(
        (command.as_str(), args.join(" ")),
        ("claude", "--version".to_owned())
    );
}

#[test]
fn uses_claude_cmd_on_windows() {
    let spawn = Sync::exiting(0);
    assert!(is_claude_cli_available(&spawn, "win32"));
    assert_eq!(spawn.call().0, "claude.cmd");
}

#[test]
fn returns_false_when_claude_exits_non_zero() {
    assert!(!is_claude_cli_available(&Sync::exiting(1), "linux"));
}

#[test]
fn returns_false_when_spawn_throws() {
    assert!(!is_claude_cli_available(&Sync::throwing("ENOENT"), "linux"));
}

#[test]
fn suggests_brew_on_macos() {
    assert!(get_claude_install_hint("darwin").contains("brew install claude"));
}

#[test]
fn always_mentions_the_npm_package() {
    assert!(get_claude_install_hint("linux").contains("@anthropic-ai/claude-code"));
}

#[test]
fn returns_an_install_hint_when_claude_is_unavailable() {
    isolated(|| async {
        let result = start_claude_login(StartClaudeLoginOptions {
            spawn: None,
            is_available: Some(Box::new(|| false)),
            grace_ms: None,
            now_ms: None,
            platform: Some("linux".to_owned()),
        })
        .await;
        assert!(!result.started);
        assert!(result.error.unwrap().contains("@anthropic-ai/claude-code"));
    });
}

#[test]
fn spawns_the_fixed_argv_and_captures_the_auth_url() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(10_000.0), 1000.0, "darwin");
        spawn
            .child
            .stdout("To sign in, open: https://claude.ai/oauth?code=abc\n");
        let result = promise.await;
        let (command, args, options) = spawn.calls.borrow()[0].clone();
        assert_eq!(command, "claude");
        assert_eq!(args, ["auth", "login", "--claudeai"]);
        assert!(options.detached);
        assert!(result.started);
        assert_eq!(
            result.url.as_deref(),
            Some("https://claude.ai/oauth?code=abc")
        );
        assert!(*spawn.child.unrefs.borrow() > 0);
    });
}

#[test]
fn resolves_after_the_grace_window_even_when_no_url_is_printed() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(50.0), 1000.0, "linux");
        sleep(60.0).await;
        let result = promise.await;
        assert!(result.started);
        assert_eq!(result.url, None);
    });
}

#[test]
fn does_not_spawn_a_second_login_while_one_is_still_in_flight() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let first = login(&spawn, Some(5.0), 1000.0, "linux");
        spawn.child.stdout("https://claude.ai/x\n");
        first.await;
        let second = login(&spawn, None, 2000.0, "linux").await;
        assert!(second.started);
        assert_eq!(spawn.calls.borrow().len(), 1);
    });
}
