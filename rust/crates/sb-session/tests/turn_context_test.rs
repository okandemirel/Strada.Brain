//! `agents/turn-context.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_session::agents::message::Message;
use sb_session::agents::turn_context::{
    TURN_CONTEXT_HEADER, append_to_last_user_turn, compose_turn_context, with_turn_context,
};
use support::{listed, message, messages, parse};

const TASK: &str = r#"{"role":"user","content":"Write notes/a.txt"}"#;
const REPLY: &str = r#"{"role":"assistant","content":"","tool_calls":[{"id":"c1","name":"file_write","input":{"path":"notes/a.txt"}}]}"#;
const RESULTS: &str = r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"File written"}]}"#;

fn one(text: &str) -> Message {
    message(&parse(text))
}

fn js(text: &str) -> JsString {
    JsString::from(text)
}

fn sent(history: &[Message], context: &str) -> Vec<Message> {
    with_turn_context(history, Some(&js(context)))
        .unwrap()
        .expect("a new list")
}

fn content_len(message: &Message) -> usize {
    match message.get("content") {
        Some(Value::Array(blocks)) => blocks.len(),
        other => panic!("no blocks: {other:?}"),
    }
}

#[test]
fn is_empty_when_every_section_is_blank() {
    let sections = [None, Some(js("")), Some(js("  \n\n "))];
    assert_eq!(compose_turn_context(&sections), js(""));
}

#[test]
fn puts_the_header_first_and_keeps_the_sections_in_order() {
    let context = compose_turn_context(&[
        Some(js("\n\n## Current Plan\n1. write")),
        None,
        Some(js("\n\n## Orchestrator Assignment\nrole\n")),
    ]);
    assert_eq!(
        context,
        js(&format!(
            "{TURN_CONTEXT_HEADER}\n\n## Current Plan\n1. write\n\n## Orchestrator Assignment\nrole"
        ))
    );
}

#[test]
fn returns_the_history_itself_when_there_is_no_context() {
    let history = vec![one(TASK)];
    // `None` is "the history itself".
    assert!(with_turn_context(&history, None).unwrap().is_none());
    assert!(
        with_turn_context(&history, Some(&js("")))
            .unwrap()
            .is_none()
    );
}

#[test]
fn appends_the_context_after_a_text_turn() {
    let task = one(TASK);
    let history = vec![task.clone()];
    let out = sent(&history, "CTX");
    assert_eq!(
        listed(&out),
        parse(r#"[{"role":"user","content":"Write notes/a.txt\n\nCTX"}]"#)
    );
    assert_eq!(listed(&history), parse(&format!("[{TASK}]")));
    assert!(!Rc::ptr_eq(&out[0], &task));
}

#[test]
fn appends_the_context_after_the_tool_results() {
    let results = one(RESULTS);
    let history = vec![one(TASK), one(REPLY), results.clone()];
    let out = sent(&history, "CTX");
    assert_eq!(listed(&out[..2]), parse(&format!("[{TASK},{REPLY}]")));
    assert_eq!(
        Value::Object((*out[2]).clone()),
        parse(
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"File written"},{"type":"text","text":"CTX"}]}"#
        )
    );
    assert_eq!(content_len(&results), 1);
}

#[test]
fn gives_a_conversation_that_ends_on_the_assistant_a_user_turn() {
    const PLAN: &str = r#"{"role":"assistant","content":"Plan: write it"}"#;
    const ONLY: &str = r#"{"role":"user","content":"CTX"}"#;
    let history = vec![one(TASK), one(PLAN)];
    assert_eq!(
        listed(&sent(&history, "CTX")),
        parse(&format!("[{TASK},{PLAN},{ONLY}]"))
    );
    assert_eq!(listed(&sent(&[], "CTX")), parse(&format!("[{ONLY}]")));
}

#[test]
fn keeps_every_earlier_request_a_prefix_of_the_next() {
    let mut history = vec![one(TASK)];
    let first = sent(&history, "iteration 1");
    history.extend(messages(&parse(&format!("[{REPLY},{RESULTS}]"))));
    let second = sent(&history, "iteration 2");
    assert_eq!(listed(&second[..1]), listed(&history[..1]));
    assert_ne!(listed(&first[..1]), listed(&second[..1]));
    let whole = json::stringify(&listed(&second)).unwrap();
    let mut prefix = json::stringify(&listed(&history[..1])).unwrap();
    prefix.pop();
    assert!(whole.starts_with(&prefix));
}

#[test]
fn adds_the_text_to_the_stored_history_at_the_turn_about_to_be_sent() {
    let task = one(TASK);
    let reply = one(REPLY);
    let mut history = vec![task.clone(), reply.clone(), one(RESULTS)];
    assert!(
        append_to_last_user_turn(&mut history, &js("## Recalled during this task\nmemory M"))
            .unwrap()
    );
    assert_eq!(
        Value::Object((*history[2]).clone()),
        parse(
            r###"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"File written"},{"type":"text","text":"## Recalled during this task\nmemory M"}]}"###
        )
    );
    assert!(Rc::ptr_eq(&history[0], &task));
    assert!(Rc::ptr_eq(&history[1], &reply));
}

#[test]
fn appends_to_a_text_turn_as_text() {
    let mut history = vec![one(r#"{"role":"user","content":"[VERIFY] run the build"}"#)];
    assert!(append_to_last_user_turn(&mut history, &js("recall")).unwrap());
    assert_eq!(
        Value::Object((*history[0]).clone()),
        parse(r#"{"role":"user","content":"[VERIFY] run the build\n\nrecall"}"#)
    );
}

#[test]
fn changes_nothing_when_the_history_does_not_end_on_a_user_turn() {
    let mut history = vec![one(TASK), one(REPLY)];
    assert!(!append_to_last_user_turn(&mut history, &js("recall")).unwrap());
    assert_eq!(listed(&history), parse(&format!("[{TASK},{REPLY}]")));
    assert!(!append_to_last_user_turn(&mut [one(TASK)], &js("")).unwrap());
    assert!(!append_to_last_user_turn(&mut [], &js("recall")).unwrap());
}
