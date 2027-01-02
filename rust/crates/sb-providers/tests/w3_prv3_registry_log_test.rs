//! `conversation-chars.test.ts` and `provider-call-log.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use common::chain::*;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderResponse, ProviderServedBy, StopReason, TokenUsage, ToolCall,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::{Meta, MetaValue};
use sb_providers::agents::providers::provider_call_log::*;
use sb_rt::date_now;

fn parsed(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// `contents` of the original's messages, from their JSON.
fn contents(list: &str) -> Vec<Value> {
    parsed(list).as_array().unwrap().to_vec()
}

fn chars(history: usize, largest: usize) -> ConversationChars {
    ConversationChars {
        history_chars: history,
        largest_message_chars: largest,
    }
}

fn text_of(n: usize, c: char) -> Value {
    Value::from(c.to_string().repeat(n).as_str())
}

#[test]
fn sums_the_history_and_names_the_largest_single_message() {
    let history = [text_of(10, 'a'), text_of(1000, 'b'), text_of(30, 'c')];
    assert_eq!(conversation_chars(Some(&history)), chars(1040, 1000));
}

#[test]
fn measures_a_structured_content_block_without_pretending_it_is_empty() {
    let block = format!(
        r#"[[{{"type":"tool_result","text":"{}"}}]]"#,
        "x".repeat(500)
    );
    let got = conversation_chars(Some(&contents(&block)));
    assert!(got.history_chars > 500);
    assert_eq!(got.largest_message_chars, got.history_chars);
}

#[test]
fn answers_zero_for_an_empty_or_absent_conversation() {
    assert_eq!(conversation_chars(Some(&[])), chars(0, 0));
    assert_eq!(conversation_chars(None), chars(0, 0));
    let nothing = [Value::Undefined, Value::Undefined];
    assert_eq!(conversation_chars(Some(&nothing)), chars(0, 0));
}

#[test]
fn does_not_throw_on_content_that_cannot_be_serialised() {
    // A value here cannot hold itself; a deeply nested one is the closest there is.
    let mut deep = Value::Array(Vec::new());
    for _ in 0..1_000 {
        deep = Value::Array(vec![deep]);
    }
    let got = conversation_chars(Some(&[deep]));
    assert_eq!(got.largest_message_chars, got.history_chars);
}

#[test]
fn names_the_turn_context_apart_from_the_system_prompt_and_the_stored_history() {
    let prompt = JsString::from("p".repeat(100).as_str());
    let messages = [text_of(40, 'h'), text_of(60, 'i')];
    let tools = contents(r#"[{"name":"file_read"}]"#);
    let context = JsString::from("c".repeat(25).as_str());
    let fields = turn_request_fields(TurnRequest {
        system_prompt: Some(&prompt),
        messages: Some(&messages),
        tools: Some(&tools),
        turn_context: Some(&context),
    });
    let tool_chars = sb_js::len16(r#"[{"name":"file_read"}]"#) as f64;
    assert_eq!(
        meta_json(&fields),
        parsed(&format!(
            r#"{{"promptChars":100,"messages":2,"tools":1,"toolChars":{tool_chars},"turnContextChars":25,"historyChars":100,"largestMessageChars":60}}"#
        ))
    );
    let empty = turn_request_fields(TurnRequest::default());
    assert_eq!(
        meta_json(&empty).get("turnContextChars"),
        Some(&Value::Number(0.0))
    );
}

/// The meta as the logger writes it.
fn meta_json(meta: &Meta) -> Value {
    let mut out = Object::new();
    for (key, value) in meta.iter() {
        let MetaValue::Data(value) = value else {
            panic!("{key:?} is not data");
        };
        out.insert(key.clone(), value.clone());
    }
    Value::Object(out)
}

// ─── logProviderCall ─────────────────────────────────────────────────────────

fn reply(stop_reason: StopReason, usage: (f64, f64), cached: Option<f64>) -> ProviderResponse {
    let mut reply = response("x");
    reply.stop_reason = stop_reason;
    reply.usage = Some(TokenUsage {
        cache_read_input_tokens: cached,
        ..common::chain::usage(usage.0, usage.1)
    });
    reply
}

fn answered(label: &str, provider: &str, ago: f64, reply: &ProviderResponse) {
    log_provider_call(
        label,
        provider,
        date_now() - ago,
        &ProviderCallOutcome::Response(reply),
        Meta::new(),
    )
    .unwrap();
}

fn threw(provider: &str, error: Thrown) {
    log_provider_call(
        "turn",
        provider,
        date_now(),
        &ProviderCallOutcome::Error(&error),
        Meta::new(),
    )
    .unwrap();
}

/// The only line the running test logged, and its meta.
fn line() -> (String, Value) {
    let lines = logs();
    assert_eq!(lines.len(), 1, "{lines:?}");
    (lines[0].message.clone(), parsed(&lines[0].meta))
}

fn holds(meta: &Value, expected: &str) {
    for (key, value) in parsed(expected).as_object().unwrap().iter() {
        assert_eq!(meta.get(&key.to_string_lossy()), Some(value), "{key:?}");
    }
}

#[test]
fn writes_one_provider_call_line_with_who_answered_how_long_and_what_it_cost() {
    world(|| async {
        let mut reply = reply(StopReason::ToolUse, (11000.0, 300.0), None);
        reply.tool_calls = vec![ToolCall {
            id: "1".into(),
            name: "file_read".to_owned().into(),
            input: Object::new().into(),
            provider_metadata: None,
        }];
        reply.served_by = Some(ProviderServedBy {
            provider: "OpenCode (Zen/Go)".to_owned(),
            model: Some("nemotron-3.5-lightning-free".to_owned()),
        });
        let mut extra = Meta::new();
        extra.insert("chatId", "cli-local");
        log_provider_call(
            "turn",
            "chain",
            date_now() - 1500.0,
            &ProviderCallOutcome::Response(&reply),
            extra,
        )
        .unwrap();
        let (message, meta) = line();
        assert_eq!(message, "Provider call");
        holds(
            &meta,
            r#"{"label":"turn","provider":"OpenCode (Zen/Go)","model":"nemotron-3.5-lightning-free","inputTokens":11000,"outputTokens":300,"stopReason":"tool_use","toolCalls":1,"chatId":"cli-local"}"#,
        );
        assert!(matches!(meta.get("ms"), Some(Value::Number(ms)) if *ms >= 1500.0));
    });
}

#[test]
fn carries_the_cached_part_of_the_input_so_a_run_can_say_what_its_prefix_cache_hit_rate_was() {
    world(|| async {
        let reply = reply(StopReason::EndTurn, (60000.0, 200.0), Some(48000.0));
        answered("turn", "chain", 0.0, &reply);
        holds(
            &line().1,
            r#"{"inputTokens":60000,"cachedInputTokens":48000}"#,
        );
    });
}

#[test]
fn writes_a_cache_share_that_came_as_0_and_which_provider_field_it_came_in() {
    world(|| async {
        let mut reply = reply(StopReason::EndTurn, (9000.0, 20.0), Some(0.0));
        if let Some(usage) = &mut reply.usage {
            usage.cache_read_field = Some("prompt_cache_hit_tokens".into());
        }
        answered("turn", "chain", 0.0, &reply);
        holds(
            &line().1,
            r#"{"inputTokens":9000,"cachedInputTokens":0,"cacheField":"prompt_cache_hit_tokens"}"#,
        );
    });
}

#[test]
fn says_nothing_about_the_cache_when_the_provider_reported_nothing_absence_is_not_zero() {
    world(|| async {
        answered(
            "turn",
            "chain",
            0.0,
            &reply(StopReason::EndTurn, (10.0, 1.0), None),
        );
        let meta = line().1;
        assert_eq!(meta.get("cachedInputTokens"), None);
        assert_eq!(meta.get("cacheField"), None);
    });
}

#[test]
fn writes_provider_call_failed_with_the_error_when_the_call_threw() {
    world(|| async {
        let error = sb_contracts::AppError::new("sent no response within 300000ms");
        threw("opencode", Thrown::Error(error));
        let (message, meta) = line();
        assert_eq!(message, "Provider call failed");
        holds(
            &meta,
            r#"{"label":"turn","provider":"opencode","error":"sent no response within 300000ms"}"#,
        );
    });
}

#[test]
fn is_the_serialized_size_of_the_tool_schemas_the_request_carries_0_when_there_are_none() {
    assert_eq!(tool_definition_chars(None), 0);
    assert_eq!(tool_definition_chars(Some(&[])), 0);
    let json = r#"[{"name":"a","description":"x","parameters":{"type":"object"}}]"#;
    assert_eq!(
        tool_definition_chars(Some(&contents(json))),
        sb_js::len16(json)
    );
}

#[test]
fn names_a_thrown_cancel_reason_object_instead_of_printing_object_object() {
    world(|| async {
        let reason = r#"{"kind":"hard-timeout","scope":"call"}"#;
        threw("opencode", Thrown::Value(parsed(reason)));
        let (message, meta) = line();
        assert_eq!(message, "Provider call failed");
        assert_eq!(meta.get("error"), Some(&Value::from(reason)));
        let boom = Thrown::Error(sb_contracts::AppError::new("boom"));
        assert_eq!(describe_thrown(&boom).to_string_lossy(), "boom");
        let plain = Thrown::Value(Value::from("plain"));
        assert_eq!(describe_thrown(&plain).to_string_lossy(), "plain");
        let undefined = Thrown::Value(Value::Undefined);
        assert_eq!(describe_thrown(&undefined).to_string_lossy(), "undefined");
    });
}

#[test]
fn keeps_a_median_of_recent_answered_turn_durations_for_the_node_budget_failures_and_other_labels_do_not_count()
 {
    // The pace is the thread's, and each test has its own.
    world(|| async {
        assert_eq!(median_turn_ms(), None);
        let ok = reply(StopReason::EndTurn, (1.0, 1.0), None);
        answered("turn", "p", 100_000.0, &ok);
        answered("turn", "p", 160_000.0, &ok);
        answered("turn", "p", 200_000.0, &ok);
        answered("streaming", "p", 900_000.0, &ok);
        log_provider_call(
            "turn",
            "p",
            date_now() - 900_000.0,
            &ProviderCallOutcome::Error(&Thrown::Error(sb_contracts::AppError::new("boom"))),
            Meta::new(),
        )
        .unwrap();
        let median = median_turn_ms().unwrap();
        assert!((160_000.0..165_000.0).contains(&median), "{median}");
        for _ in 0..25 {
            note_turn_duration(1_000.0);
        }
        // The rolling window forgets the old pace.
        assert_eq!(median_turn_ms(), Some(1_000.0));
    });
}
