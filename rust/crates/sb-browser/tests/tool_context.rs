//! `browser-automation.context.test.ts`: the context a session is made with, and one browser per
//! chat participant.

mod support;

use std::future::Future;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json;
use support::browser::*;
use support::*;

const NAVIGATE: &str = r#"{"action":"navigate","url":"https://public.example/"}"#;
const GET_CONTENT: &str = r#"{"action":"get_content"}"#;

/// Runs one test with a fresh tool, disposed after it.
fn with_tool<F: Future<Output = ()>>(test: impl FnOnce(Rc<Rig>) -> F + 'static) {
    on_rt(async move {
        let at = Rc::new(rig(Tab::at("https://public.example/")));
        test(at.clone()).await;
        at.tool.dispose().await.expect("disposed");
    });
}

fn service_worker_context() -> ToolContext {
    context("/tmp/test", "/tmp/test-sw-context")
}

fn made(at: &Rig) -> Vec<ContextOptions> {
    at.browser.seen.contexts.borrow().clone()
}

// ── Plan 4.6 (a) service workers ──

#[test]
fn blocks_service_workers_on_the_context_it_creates() {
    with_tool(async |at| {
        let result = execute(&at.tool, NAVIGATE, &service_worker_context()).await;
        assert!(!is_error(&result), "{}", text(&result));
        assert_eq!(made(&at).len(), 1);
        assert_eq!(made(&at)[0].service_workers, "block");
    });
}

#[test]
fn still_sets_the_viewport_and_user_agent_and_installs_the_route() {
    with_tool(async |at| {
        execute(
            &at.tool,
            r#"{"action":"navigate","url":"https://public.example/","viewport":{"width":800,"height":600}}"#,
            &service_worker_context(),
        )
        .await;
        let options = made(&at).remove(0);
        assert_eq!(
            options.viewport,
            json::parse(r#"{"width":800,"height":600}"#).expect("JSON")
        );
        assert!(options.user_agent.contains("Chrome/"));
        let routes = at.browser.context.policy.routes.borrow().clone();
        assert!(routes.contains(&"**/*".to_owned()));
    });
}

#[test]
fn the_exported_contract_and_the_created_context_agree() {
    with_tool(async |at| {
        execute(&at.tool, NAVIGATE, &service_worker_context()).await;
        assert_eq!(made(&at)[0].service_workers, POLICY_CONTEXT_SERVICE_WORKERS);
    });
}

// ── One browser per chat participant (TLS-11) ──

fn participant(chat: &str, user: &str) -> ToolContext {
    ToolContext {
        chat_id: Some(chat.to_owned()),
        user_id: Some(user.to_owned()),
        ..context("/tmp/test", "/tmp/test-shared")
    }
}

#[test]
fn two_chats_on_one_project_get_separate_browser_contexts() {
    with_tool(async |at| {
        execute(&at.tool, NAVIGATE, &participant("a", "u1")).await;
        execute(&at.tool, NAVIGATE, &participant("b", "u2")).await;
        assert_eq!(made(&at).len(), 2);
    });
}

#[test]
fn two_users_in_one_group_chat_get_separate_browser_contexts() {
    with_tool(async |at| {
        execute(&at.tool, NAVIGATE, &participant("g", "u1")).await;
        execute(&at.tool, NAVIGATE, &participant("g", "u2")).await;
        assert_eq!(made(&at).len(), 2);
    });
}

#[test]
fn one_users_later_call_in_the_same_chat_reuses_their_browser() {
    with_tool(async |at| {
        execute(&at.tool, NAVIGATE, &participant("g", "u1")).await;
        let content = execute(&at.tool, GET_CONTENT, &participant("g", "u1")).await;
        assert!(!text(&content).contains("No active browser session"));
        assert_eq!(made(&at).len(), 1);
    });
}

#[test]
fn another_user_cannot_read_a_page_they_never_opened() {
    with_tool(async |at| {
        execute(&at.tool, NAVIGATE, &participant("g", "u1")).await;
        let other = execute(&at.tool, GET_CONTENT, &participant("g", "u2")).await;
        assert!(
            text(&other).contains("No active browser session"),
            "{}",
            text(&other)
        );
    });
}
