//! `src/common/openai-codex-login.test.ts`
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::rc::Rc;

use common::{Spawn, Sync, isolated};
use sb_js::JsString;
use sb_providers::common::openai_codex_login::*;
use sb_rt::{Task, sleep};

fn login(
    spawn: &Rc<Spawn>,
    grace_ms: Option<f64>,
    now_ms: f64,
    platform: Option<&str>,
) -> Task<CodexLoginStart> {
    start_codex_login(StartCodexLoginOptions {
        spawn: Some(spawn.clone()),
        is_available: Some(Box::new(|| true)),
        grace_ms,
        now_ms: Some(now_ms),
        platform: platform.map(str::to_owned),
    })
}

fn text(value: Option<JsString>) -> Option<String> {
    value.map(|v| v.to_string_lossy())
}

#[test]
fn returns_true_when_codex_version_exits_0() {
    let spawn = Sync::exiting(0);
    assert!(is_codex_cli_available(&spawn, "linux"));
    let (command, args, options) = spawn.call();
    assert_eq!(
        (command.as_str(), args.join(" ")),
        ("codex", "--version".to_owned())
    );
    assert_eq!(options.shell, Some(false));
}

#[test]
fn probes_codex_cmd_through_a_shell_on_windows() {
    let spawn = Sync::exiting(0);
    assert!(is_codex_cli_available(&spawn, "win32"));
    let (command, _, options) = spawn.call();
    assert_eq!(command, "codex.cmd");
    assert_eq!(options.shell, Some(true));
}

#[test]
fn returns_false_when_codex_exits_non_zero() {
    let platform = sb_providers::common::cli_process::process_platform();
    assert!(!is_codex_cli_available(&Sync::exiting(1), &platform));
}

#[test]
fn returns_false_when_spawn_throws() {
    let platform = sb_providers::common::cli_process::process_platform();
    assert!(!is_codex_cli_available(
        &Sync::throwing("ENOENT"),
        &platform
    ));
}

#[test]
fn suggests_brew_on_macos() {
    assert!(get_codex_install_hint("darwin").contains("brew install codex"));
}

#[test]
fn always_mentions_the_npm_package() {
    assert!(get_codex_install_hint("linux").contains("@openai/codex"));
}

#[test]
fn returns_an_install_hint_when_codex_is_unavailable() {
    isolated(|| async {
        let result = start_codex_login(StartCodexLoginOptions {
            spawn: None,
            is_available: Some(Box::new(|| false)),
            grace_ms: None,
            now_ms: None,
            platform: None,
        })
        .await;
        assert!(!result.started);
        assert!(text(result.error).unwrap().contains("@openai/codex"));
    });
}

#[test]
fn spawns_codex_login_detached_and_captures_the_auth_url_from_stdout() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(10_000.0), 1000.0, Some("linux"));
        spawn
            .child
            .stdout("To sign in, open: https://auth.openai.com/oauth?code=abc\n");
        let result = promise.await;
        let (command, args, options) = spawn.calls.borrow()[0].clone();
        assert_eq!(command, "codex");
        assert_eq!(args, ["login"]);
        assert!(options.detached);
        assert!(result.started);
        assert_eq!(
            text(result.url).as_deref(),
            Some("https://auth.openai.com/oauth?code=abc")
        );
        assert!(*spawn.child.unrefs.borrow() > 0);
    });
}

#[test]
fn spawns_codex_cmd_through_a_shell_on_windows() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(10_000.0), 1000.0, Some("win32"));
        spawn
            .child
            .stdout("https://auth.openai.com/oauth?code=abc\n");
        promise.await;
        let (command, _, options) = spawn.calls.borrow()[0].clone();
        assert_eq!(command, "codex.cmd");
        assert!(options.shell);
    });
}

#[test]
fn resolves_after_the_grace_window_even_when_no_url_is_printed() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(50.0), 1000.0, None);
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
        let first = login(&spawn, Some(5.0), 1000.0, None);
        spawn.child.stdout("https://auth.openai.com/x\n");
        first.await;
        let second = login(&spawn, None, 2000.0, None).await;
        assert!(second.started);
        assert_eq!(spawn.calls.borrow().len(), 1);
    });
}

const REAL_AUTH_URL: &str = "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_test\
&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&scope=openid%20profile%20email%20offline_access\
&code_challenge=abc&code_challenge_method=S256&state=xyz&originator=codex_cli_rs";

fn real_output() -> String {
    format!(
        "Starting local login server on http://localhost:1455.\n\
         If your browser did not open, navigate to this URL to authenticate:\n\n\
         {REAL_AUTH_URL}\n\n\
         On a remote or headless machine? Use `codex login --device-auth` instead.\n"
    )
}

#[test]
fn links_the_openai_sign_in_page_not_the_local_callback_server_in_one_write() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(10_000.0), 1000.0, Some("linux"));
        spawn.child.stderr(&real_output());
        let result = promise.await;
        assert!(result.started);
        assert_eq!(text(result.url).as_deref(), Some(REAL_AUTH_URL));
    });
}

#[test]
fn links_the_whole_sign_in_page_when_the_output_arrives_piece_by_piece() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(10_000.0), 1000.0, Some("linux"));
        let output = real_output();
        let first = "Starting local login server on http://localhost:";
        let at = output.find(REAL_AUTH_URL).unwrap() + 40;
        spawn.child.stderr(first);
        spawn.child.stderr(&output[first.len()..at]);
        spawn.child.stderr(&output[at..]);
        assert_eq!(text(promise.await.url).as_deref(), Some(REAL_AUTH_URL));
    });
}

#[test]
fn reports_a_login_that_exits_with_an_error_before_any_sign_in_page_as_not_started() {
    isolated(|| async {
        let spawn = Rc::new(Spawn::default());
        let promise = login(&spawn, Some(10_000.0), 1000.0, Some("linux"));
        spawn
            .child
            .stderr("Error: Address already in use (os error 48)\n");
        spawn.child.exit(1);
        let result = promise.await;
        assert!(!result.started);
        assert!(
            text(result.error)
                .unwrap()
                .contains("Address already in use")
        );
    });
}
