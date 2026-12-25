//! `src/agents/providers/chat-scope.test.ts`. The provider that sends the header (opencode.ts)
//! and the orchestrator are later units': a stand-in reads the chat when it is asked, as that
//! provider does, and a task context stands for the orchestrator's in its `ChatScopedStorage`.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

use std::cell::Cell;
use std::rc::Rc;

use sb_providers::agents::providers::chat_scope::*;
use sb_rt::{run, start, yield_now};

thread_local!(static BUILT: Cell<u32> = const { Cell::new(0) });

struct Provider {
    own: String,
}

impl Provider {
    fn new() -> Self {
        let n = BUILT.get();
        BUILT.set(n + 1);
        Self {
            own: chat_session_id(&format!("instance-{n}")),
        }
    }

    /// The session header of one request; the chat is read when the call is made.
    fn ask(&self) -> String {
        current_chat_id().map_or_else(|| self.own.clone(), |chat| chat_session_id(&chat))
    }
}

#[test]
fn one_chat_sends_the_same_session_id_on_every_call_and_two_chats_send_different_ones() {
    let provider = Provider::new();
    let first = with_chat_scope("chat-a", || provider.ask());
    let again = with_chat_scope("chat-a", || provider.ask());
    let other = with_chat_scope("chat-b", || provider.ask());
    assert_eq!(first, chat_session_id("chat-a"));
    assert_eq!(again, first);
    assert_eq!(other, chat_session_id("chat-b"));
    assert_ne!(other, first);
}

#[test]
fn the_chat_keeps_its_session_on_another_account_and_the_raw_chat_id_is_not_sent() {
    let on_first = with_chat_scope("telegram-12345", || Provider::new().ask());
    let on_second = with_chat_scope("telegram-12345", || Provider::new().ask());
    assert_eq!(on_second, on_first);
    let groups: Vec<usize> = on_first.split('-').map(str::len).collect();
    assert_eq!(groups, [8, 4, 4, 4, 12]);
    assert!(
        on_first
            .chars()
            .all(|c| c == '-' || matches!(c, '0'..='9' | 'a'..='f'))
    );
    assert!(!on_first.contains("12345"));
}

#[test]
fn a_call_outside_any_chat_keeps_the_providers_own_id() {
    let provider = Provider::new();
    let (outside, again, other) = (provider.ask(), provider.ask(), Provider::new().ask());
    assert_eq!(current_chat_id(), None);
    assert_eq!(again, outside);
    assert_ne!(other, outside);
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
    let sent = run(async {
        let scope = Rc::new(ChatScopedStorage::<Task>::new());
        let outer = scope.clone();
        scope
            .run(Task { chat: "chat-a" }, || {
                start(async move {
                    let provider = Rc::new(Provider::new());
                    let mut sent = vec![provider.ask()];
                    yield_now().await;
                    let inner = provider.clone();
                    let nested = outer.run(Task { chat: "chat-b" }, || {
                        start(async move {
                            yield_now().await;
                            inner.ask()
                        })
                    });
                    sent.push(nested.await);
                    sent.push(provider.ask());
                    sent
                })
            })
            .await
    });
    let ids = ["chat-a", "chat-b", "chat-a"].map(chat_session_id);
    assert_eq!(sent.unwrap(), ids);
}
