//! A session's tool call without a name reaches a provider without one.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_js::json::{self, Value};
use sb_session::agents::message::to_contract;

#[test]
fn a_call_keeps_the_name_it_had() {
    let stored = json::parse(
        r#"{"role":"assistant","content":"","tool_calls":[
            {"id":"a","input":{}},{"id":"b","name":null,"input":{}},{"id":"c","name":7,"input":{}}]}"#,
    )
    .unwrap();
    let ConversationMessage::Assistant(message) = to_contract(stored.as_object().unwrap()) else {
        panic!("not an assistant message");
    };
    let names: Vec<Value> = message
        .tool_calls
        .unwrap()
        .iter()
        .map(|call| call.name.value())
        .collect();
    assert_eq!(names, [Value::Undefined, Value::Null, Value::Number(7.0)]);
}
