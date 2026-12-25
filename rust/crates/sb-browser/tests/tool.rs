//! `BrowserAutomationTool` of `browser-automation.test.ts`: the fallback download, download
//! containment, the schema, the URL policy, the input checks and the external block.

mod support;

use std::os::unix::fs::symlink;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::Value;
use sb_replay::TempDir;
use support::browser::*;
use support::*;

fn plain_rig() -> Rig {
    rig(Tab::at("about:blank"))
}

fn test_context() -> ToolContext {
    context("/tmp/test", "/tmp/test")
}

async fn dispose(rig: &Rig) {
    rig.tool.dispose().await.expect("disposed");
}

// ── fallbackDownload, Codex round 6 #12 ──

#[test]
fn r6_12_downloads_through_the_pinned_transport() {
    on_rt(async {
        let at = plain_rig();
        let scratch = TempDir::new().expect("a temporary folder");
        at.dns.set("files.example", PUBLIC_V4);
        at.net.answer(Answer::ok("payload-bytes"));
        let target = format!("{}/strada-round6-download.bin", scratch.path());

        let result = at
            .tool
            .fallback_download("https://files.example/a.bin", &target, None)
            .await;

        assert!(!is_error(&result), "{}", text(&result));
        assert!(text(&result).contains("Downloaded to"));
        // There is no other way out than the transport the tool was given.
        assert_eq!(at.net.fetches(), 1);
        assert_eq!(at.net.agents.borrow().len(), 1);
        let agent = at.net.agents.borrow()[0].clone();
        assert!(Rc::ptr_eq(&at.net.sent(0).agent, &agent));
        assert_eq!(at.net.sent(0).redirect, "manual");
        let pinned = agent.pinned("files.example");
        assert_eq!(pinned.len(), 1);
        assert_eq!(
            (pinned[0].address.as_str(), pinned[0].family),
            (PUBLIC_V4, 4)
        );
        assert!(agent.closed.get());
        dispose(&at).await;
    });
}

#[test]
fn r6_12_refuses_a_download_redirect_into_the_network_at_the_hop() {
    on_rt(async {
        let at = plain_rig();
        let scratch = TempDir::new().expect("a temporary folder");
        at.dns.set("internal.corp", "10.0.0.5");
        at.net
            .answer(Answer::redirect(302, "http://internal.corp/secret.bin"));
        at.net.answer(Answer::ok("SHOULD NOT BE FETCHED"));

        let target = format!("{}/strada-round6-never.bin", scratch.path());
        let result = at
            .tool
            .fallback_download("https://files.example/a.bin", &target, None)
            .await;

        assert!(is_error(&result));
        assert!(
            text(&result).contains("Download blocked"),
            "{}",
            text(&result)
        );
        assert!(text(&result).contains("10.0.0.5"), "{}", text(&result));
        assert_eq!(at.net.fetches(), 1);
        dispose(&at).await;
    });
}

#[test]
fn r6_12_reapplies_the_block_patterns_to_every_redirect_hop() {
    on_rt(async {
        let at = plain_rig();
        let scratch = TempDir::new().expect("a temporary folder");
        at.net.answer(Answer::redirect(
            302,
            "https://files.example/admin/dump.bin",
        ));
        let target = format!("{}/strada-round6-never.bin", scratch.path());
        let result = at
            .tool
            .fallback_download("https://files.example/a.bin", &target, None)
            .await;
        assert!(is_error(&result));
        assert!(
            text(&result).contains("blocked pattern"),
            "{}",
            text(&result)
        );
        assert_eq!(at.net.fetches(), 1);
        dispose(&at).await;
    });
}

// ── Download containment follows symlinks (TLS-13) ──

#[test]
fn tls_13_refuses_a_symlinked_directory_out_of_the_project_and_a_protected_name() {
    on_rt(async {
        let at = plain_rig();
        let root = TempDir::new().expect("a temporary folder");
        let outside = TempDir::new().expect("a temporary folder");
        symlink(outside.path(), format!("{}/link", root.path())).expect("a link");
        let context = context(&root.path(), &root.path());
        for download_path in ["link/payload.bin", "config/.env"] {
            let input = format!(
                r#"{{"action":"download","url":"https://files.example/a.bin","downloadPath":"{download_path}"}}"#
            );
            let result = execute(&at.tool, &input, &context).await;
            assert!(is_error(&result), "{download_path}");
            assert!(
                text(&result).contains("Download path refused"),
                "{download_path}: {}",
                text(&result)
            );
        }
        dispose(&at).await;
    });
}

#[test]
fn tls_13_the_fallback_writer_does_not_follow_a_symlinked_final_component() {
    on_rt(async {
        let at = plain_rig();
        let root = TempDir::new().expect("a temporary folder");
        let outside = TempDir::new().expect("a temporary folder");
        let victim = format!("{}/victim.txt", outside.path());
        let target = format!("{}/out.bin", root.path());
        std::fs::write(&victim, "original").expect("a file");
        symlink(&victim, &target).expect("a link");
        at.dns.set("files.example", PUBLIC_V4);
        at.net.answer(Answer::ok("payload-bytes"));

        let result = at
            .tool
            .fallback_download("https://files.example/a.bin", &target, Some(&root.path()))
            .await;

        assert!(is_error(&result), "{}", text(&result));
        assert_eq!(
            std::fs::read_to_string(&victim).expect("the file"),
            "original"
        );
        dispose(&at).await;
    });
}

// ── schema ──

#[test]
fn schema_should_have_correct_name() {
    on_rt(async {
        let at = plain_rig();
        assert_eq!(at.tool.name(), "browser_automation");
        dispose(&at).await;
    });
}

#[test]
fn schema_should_have_input_schema_defined() {
    on_rt(async {
        let at = plain_rig();
        let schema = at.tool.input_schema();
        assert_eq!(schema.get("type"), Some(&Value::String("object".into())));
        assert!(
            schema
                .get("properties")
                .and_then(|p| p.get("action"))
                .is_some()
        );
        dispose(&at).await;
    });
}

// ── security ──

/// Runs one call in `/tmp/test` and gives its text, the call being an error.
async fn refused(at: &Rig, input: &str) -> String {
    let result = execute(&at.tool, input, &test_context()).await;
    assert!(is_error(&result), "{input}: {}", text(&result));
    text(&result)
}

/// The one call is an error whose text holds `expected`.
fn refuses(input: &'static str, expected: &'static str) {
    on_rt(async move {
        let at = plain_rig();
        let content = refused(&at, input).await;
        assert!(content.contains(expected), "{content}");
        dispose(&at).await;
    });
}

#[test]
fn security_should_block_localhost_urls() {
    refuses(
        r#"{"action":"navigate","url":"http://localhost:8080/test"}"#,
        "Localhost",
    );
}

#[test]
fn security_should_block_file_urls() {
    refuses(
        r#"{"action":"navigate","url":"file:///etc/passwd"}"#,
        "file://",
    );
}

#[test]
fn security_should_block_javascript_urls() {
    refuses(r#"{"action":"navigate","url":"javascript:alert(1)"}"#, "");
}

#[test]
fn security_should_block_private_ip_ranges() {
    refuses(
        r#"{"action":"navigate","url":"http://192.168.1.1/admin"}"#,
        "Private IP",
    );
}

#[test]
fn security_should_block_urls_matching_blocked_patterns() {
    refuses(
        r#"{"action":"navigate","url":"https://example.com/admin"}"#,
        "blocked pattern",
    );
}

#[test]
fn security_should_block_navigate_to_a_hostname_that_resolves_to_a_private_address() {
    on_rt(async {
        let at = plain_rig();
        at.dns.set("public-looking.example", "10.0.0.1");
        let content = refused(
            &at,
            r#"{"action":"navigate","url":"https://public-looking.example/"}"#,
        )
        .await;
        assert!(content.contains("10.0.0.1"), "{content}");
        assert!(at.dns.looked_up("public-looking.example"));
        dispose(&at).await;
    });
}

#[test]
fn security_should_block_navigate_to_decimal_hex_octal_loopback_spellings() {
    on_rt(async {
        let at = plain_rig();
        for url in [
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://127.1/",
        ] {
            refused(&at, &format!(r#"{{"action":"navigate","url":"{url}"}}"#)).await;
        }
        dispose(&at).await;
    });
}

#[test]
fn security_should_block_download_from_a_hostname_that_resolves_to_link_local_metadata() {
    on_rt(async {
        let at = plain_rig();
        at.dns.set("meta.example", "169.254.169.254");
        let content = refused(
            &at,
            r#"{"action":"download","url":"http://meta.example/latest/","downloadPath":"x.bin"}"#,
        )
        .await;
        assert!(content.contains("169.254.169.254"), "{content}");
        dispose(&at).await;
    });
}

// ── actions without navigation ──

#[test]
fn actions_should_require_url_for_navigate_action() {
    refuses(r#"{"action":"navigate"}"#, "URL is required");
}

#[test]
fn actions_should_require_selector_for_click_action() {
    refuses(r#"{"action":"click"}"#, "Selector is required");
}

#[test]
fn actions_should_require_selector_for_type_action() {
    refuses(
        r#"{"action":"type","text":"hello"}"#,
        "Selector is required",
    );
}

#[test]
fn actions_should_require_text_for_type_action() {
    refuses(
        r##"{"action":"type","selector":"#input"}"##,
        "Text is required",
    );
}

#[test]
fn actions_should_return_error_when_no_session_exists() {
    refuses(
        r##"{"action":"click","selector":"#button"}"##,
        "No active browser session",
    );
}

// ── input validation ──

#[test]
fn validation_should_reject_invalid_urls() {
    refuses(r#"{"action":"navigate","url":"not-a-valid-url"}"#, "");
}

#[test]
fn validation_should_reject_unknown_actions() {
    refuses(r#"{"action":"unknown_action"}"#, "Unknown action");
}

// ── external: the product's browser, sockets and resolver ──

const EXTERNAL: &str = r#"{"action":"navigate","url":"https://example.com"}"#;

/// Navigates to example.com and then runs `input`.
fn on_example_com(input: Option<&'static str>, check: fn(&ToolExecutionResult)) {
    on_rt(async move {
        let tool =
            BrowserAutomationTool::new(sb_browser::playwright::product_deps()).expect("the tool");
        let working = TempDir::new().expect("a temporary folder");
        let context = context(&working.path(), &working.path());
        let mut result = execute(&tool, EXTERNAL, &context).await;
        if let Some(input) = input {
            result = execute(&tool, input, &context).await;
        }
        check(&result);
        tool.dispose().await.expect("disposed");
    });
}

#[test]
#[ignore = "needs a real network and browser (EXTERNAL_TESTS in the original)"]
fn external_should_navigate_to_external_urls() {
    on_example_com(None, |result| {
        assert!(!is_error(result), "{}", text(result));
        assert!(text(result).contains("example.com"));
    });
}

#[test]
#[ignore = "needs a real network and browser (EXTERNAL_TESTS in the original)"]
fn external_should_get_page_content() {
    on_example_com(Some(r#"{"action":"get_content"}"#), |result| {
        assert!(!is_error(result), "{}", text(result));
        assert!(text(result).contains("Example Domain"));
    });
}

#[test]
#[ignore = "needs a real network and browser (EXTERNAL_TESTS in the original)"]
fn external_should_evaluate_javascript() {
    let input = r#"{"action":"evaluate","script":"document.title"}"#;
    on_example_com(Some(input), |result| {
        assert!(!is_error(result), "{}", text(result));
        assert!(text(result).contains("Example Domain"));
    });
}

#[test]
#[ignore = "needs a real network and browser (EXTERNAL_TESTS in the original)"]
fn external_should_block_dangerous_javascript() {
    let input = r#"{"action":"evaluate","script":"eval('alert(1)')"}"#;
    on_example_com(Some(input), |result| {
        assert!(is_error(result), "{}", text(result));
        assert!(
            text(result).contains("blocked patterns"),
            "{}",
            text(result)
        );
    });
}

#[test]
#[ignore = "needs a real network and browser (EXTERNAL_TESTS in the original)"]
fn external_should_take_screenshots() {
    on_example_com(Some(r#"{"action":"screenshot"}"#), |result| {
        assert!(!is_error(result), "{}", text(result));
        assert!(text(result).contains("Screenshot saved"));
        let metadata = result.metadata.as_ref().expect("metadata");
        assert!(metadata.extra.get("path").is_some());
    });
}
