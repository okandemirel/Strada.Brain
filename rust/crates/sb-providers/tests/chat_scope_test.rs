//! `src/agents/providers/chat-scope.test.ts`: the OpenCode provider over a server on this machine.
//! The orchestrator is the engine's: a task context stands for its own in `ChatScopedStorage`.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::rc::Rc;

use common::wire::{Server, json_reply, run};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_providers::agents::providers::chat_scope::*;
use sb_providers::agents::providers::openai::OpenAiProvider;
use sb_providers::agents::providers::opencode;
use sb_rt::{start, yield_now};

const REPLY: &str = r#"{"choices":[{"message":{"content":"ok","tool_calls":[]},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":1}}"#;

fn server() -> Server {
    Server::new((0..8).map(|_| json_reply(200, REPLY)).collect())
}

fn provider(server: &Server, key: &str) -> Rc<OpenAiProvider> {
    Rc::new(
        opencode::new(
            &["test-", key].concat(),
            "deepseek-v4-flash",
            &server.origin(),
            "opencode",
            server.deps(),
        )
        .unwrap(),
    )
}

async fn ask(provider: Rc<OpenAiProvider>) {
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text("hi".into()),
    })];
    provider
        .chat(&JsString::from("system"), messages, vec![], None)
        .await
        .unwrap();
}

/// `withChatScope(chat, () => ask(provider))`.
async fn ask_in(chat: &str, provider: &Rc<OpenAiProvider>) {
    let provider = provider.clone();
    with_chat_scope(chat, || start(ask(provider))).await;
}

/// The x-opencode-session of every request the server got, in order.
fn sessions(server: &Server) -> Vec<String> {
    server
        .requests()
        .iter()
        .map(|request| {
            let header = request
                .headers
                .iter()
                .find(|(name, _)| name == "x-opencode-session");
            header.unwrap().1.clone()
        })
        .collect()
}

#[test]
fn one_chat_sends_the_same_session_id_on_every_call_and_two_chats_send_different_ones() {
    run(|| async {
        let server = server();
        let provider = provider(&server, "one");
        ask_in("chat-a", &provider).await;
        ask_in("chat-a", &provider).await;
        ask_in("chat-b", &provider).await;
        let sent = sessions(&server);
        assert_eq!(sent[0], chat_session_id("chat-a"));
        assert_eq!(sent[1], sent[0]);
        assert_eq!(sent[2], chat_session_id("chat-b"));
        assert_ne!(sent[2], sent[0]);
    });
}

#[test]
fn the_chat_keeps_its_session_on_another_account_and_the_raw_chat_id_is_not_sent() {
    run(|| async {
        let server = server();
        ask_in("telegram-12345", &provider(&server, "a")).await;
        ask_in("telegram-12345", &provider(&server, "b")).await;
        let sent = sessions(&server);
        assert_eq!(sent[1], sent[0]);
        let groups: Vec<usize> = sent[0].split('-').map(str::len).collect();
        assert_eq!(groups, [8, 4, 4, 4, 12]);
        assert!(
            sent[0]
                .chars()
                .all(|c| c == '-' || matches!(c, '0'..='9' | 'a'..='f'))
        );
        assert!(!sent[0].contains("12345"));
    });
}

#[test]
fn a_call_outside_any_chat_keeps_the_providers_own_id() {
    run(|| async {
        let server = server();
        let first = provider(&server, "one");
        ask(first.clone()).await;
        ask(first).await;
        ask(provider(&server, "one")).await;
        let sent = sessions(&server);
        assert_eq!(current_chat_id(), None);
        assert_eq!(sent[1], sent[0]);
        assert_ne!(sent[2], sent[0]);
    });
}

struct Task {
    chat: &'static str,
}

impl ChatContext for Task {
    fn chat_id(&self) -> &str {
        self.chat
    }
}

#[test]
fn the_task_scope_names_its_chat_and_a_nested_scopes_chat_wins_inside_it() {
    run(|| async {
        let server = server();
        let provider = provider(&server, "one");
        let scope = Rc::new(ChatScopedStorage::<Task>::new());
        let outer = scope.clone();
        scope
            .run(Task { chat: "chat-a" }, || {
                start(async move {
                    ask(provider.clone()).await;
                    yield_now().await;
                    let inner = provider.clone();
                    let nested = outer.run(Task { chat: "chat-b" }, || start(ask(inner)));
                    nested.await;
                    ask(provider).await;
                })
            })
            .await;
        let ids = ["chat-a", "chat-b", "chat-a"].map(chat_session_id);
        assert_eq!(sessions(&server), ids);
    });
}
