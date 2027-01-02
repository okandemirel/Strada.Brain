//! `src/agents/providers/tool-pairing.test.ts`; its adapter cases are later units'.
#![allow(clippy::unwrap_used)]

use sb_contracts::agents::providers::provider_core_interface::*;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::tool_pairing::repair_conversation_tool_pairing;

fn call(id: &str) -> ToolCall {
    let input: Object = [("path", Value::from(format!("{id}.cs").as_str()))]
        .into_iter()
        .collect();
    ToolCall {
        id: id.into(),
        name: "file_read".to_owned().into(),
        input: input.into(),
        provider_metadata: None,
    }
}

fn result(id: &str, content: &str) -> MessageContent {
    MessageContent::ToolResult {
        tool_use_id: id.into(),
        content: content.into(),
        is_error: None,
    }
}

fn note(text: &str) -> MessageContent {
    MessageContent::Text { text: text.into() }
}

fn user(text: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(text.into()),
    })
}

fn blocks(content: Vec<MessageContent>) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Blocks(content),
    })
}

fn assistant(text: &str, ids: Option<&[&str]>) -> ConversationMessage {
    ConversationMessage::Assistant(AssistantMessage {
        content: text.into(),
        tool_calls: ids.map(|ids| ids.iter().map(|id| call(id)).collect()),
        stop_reason: None,
    })
}

fn content(message: &ConversationMessage) -> &[MessageContent] {
    match message {
        ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(blocks),
        }) => blocks,
        other => panic!("no blocks: {other:?}"),
    }
}

fn is_error_answer(block: &MessageContent, id: &str) -> bool {
    matches!(block, MessageContent::ToolResult { tool_use_id, is_error: Some(true), .. } if *tool_use_id == id.into())
}

#[test]
fn answers_a_call_whose_result_never_arrived_with_an_error_result() {
    let repaired = repair_conversation_tool_pairing(&[
        user("read both"),
        assistant("", Some(&["a", "b"])),
        blocks(vec![result("a", "ok")]),
        user("and then?"),
    ]);
    let answer = content(&repaired[2]);
    assert_eq!(answer.len(), 2);
    assert_eq!(answer[0], result("a", "ok"));
    assert!(is_error_answer(&answer[1], "b"));
}

#[test]
fn adds_the_answer_turn_when_the_call_was_the_last_thing_in_the_history() {
    let repaired = repair_conversation_tool_pairing(&[user("go"), assistant("", Some(&["a"]))]);
    assert_eq!(repaired.len(), 3);
    assert!(is_error_answer(&content(&repaired[2])[0], "a"));
}

#[test]
fn folds_a_result_whose_call_is_gone_into_text_keeping_what_it_said() {
    let repaired = repair_conversation_tool_pairing(&[blocks(vec![
        result("gone", "found 3 files"),
        note("continue"),
    ])]);
    let content = content(&repaired[0]);
    assert!(
        !content
            .iter()
            .any(|b| matches!(b, MessageContent::ToolResult { .. }))
    );
    assert!(
        matches!(&content[0], MessageContent::Text { text } if text.to_string_lossy().contains("found 3 files"))
    );
}

#[test]
fn puts_results_first_in_call_order_ahead_of_the_users_text_in_the_same_turn() {
    let repaired = repair_conversation_tool_pairing(&[
        assistant("", Some(&["a", "b"])),
        blocks(vec![note("note"), result("b", "ok"), result("a", "ok")]),
    ]);
    assert_eq!(
        content(&repaired[1]),
        [result("a", "ok"), result("b", "ok"), note("note")]
    );
}

#[test]
fn leaves_a_history_with_no_tool_calls_untouched() {
    let plain = [user("hi"), assistant("hello", None)];
    assert_eq!(repair_conversation_tool_pairing(&plain), plain);
}
