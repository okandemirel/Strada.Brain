//! `agents/session-compaction*.test.ts`. All data is invented.

mod support;

use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::{JsString, len16};
use sb_session::agents::conversation_normalizer::normalize_conversation;
use sb_session::agents::message::{
    Message, assistant, content, member, message, object, role_is, text_block, user,
};
use sb_session::agents::orchestrator_session_manager_task_turn::{
    is_task_turn, push_system_turn, task_turn,
};
use sb_session::agents::session_compaction::{
    COMPACTION_CONVERSATION_FLOOR_RATIO, COMPACTION_TARGET_FLOOR_TOKENS, COMPACTION_TARGET_RATIO,
    COMPACTION_TRIGGER_RATIO, CompactionDecisionInput, CompactionOptions, CompactionResult,
    MAX_ROLLING_SUMMARY_CHARS, cap_rolling_summary, compact_for_retry, compact_session,
    decide_compaction, drop_orphan_tool_messages, estimate_tokens, image_note,
    is_hard_timeout_error, tool_schema_tokens,
};
use support::{listed, parse};

// --- helpers ---------------------------------------------------------------

fn s(text: &str) -> Value {
    Value::from(text)
}

fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(object(members))
}

fn pad_end(text: &str, chars: usize, filler: &str) -> String {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let fill: Vec<u16> = filler.encode_utf16().collect();
    let missing = chars.saturating_sub(units.len());
    units.extend(fill.iter().copied().cycle().take(missing));
    String::from_utf16(&units).expect("ASCII filler")
}

fn call(id: &str, name: &str, input: Value) -> Value {
    obj([("id", s(id)), ("name", s(name)), ("input", input)])
}

fn calling(text: &str, calls: Vec<Value>) -> Message {
    Rc::new(object([
        ("role", s("assistant")),
        ("content", s(text)),
        ("tool_calls", Value::Array(calls)),
    ]))
}

fn result_block(id: &str, held: impl Into<Value>) -> Value {
    obj([
        ("type", s("tool_result")),
        ("tool_use_id", s(id)),
        ("content", held.into()),
    ])
}

fn answering(id: &str, held: impl Into<Value>) -> Message {
    user(Value::Array(vec![result_block(id, held)]))
}

fn image_data(data: &str) -> Value {
    obj([
        ("type", s("image")),
        (
            "source",
            obj([
                ("type", s("base64")),
                ("media_type", s("image/png")),
                ("data", s(data)),
            ]),
        ),
    ])
}

fn image(tag: &str) -> Value {
    image_data(&format!("iVBORw0KGgo{tag}"))
}

fn options(max_tokens: f64) -> CompactionOptions {
    CompactionOptions {
        max_tokens,
        ..Default::default()
    }
}

fn run(messages: &[Message], options: CompactionOptions) -> CompactionResult {
    compact_session(messages, &options).expect("compaction")
}

fn keeping(messages: &[Message], max_tokens: f64, preserve: usize) -> CompactionResult {
    run(
        messages,
        CompactionOptions {
            preserve_recent: Some(preserve),
            ..options(max_tokens)
        },
    )
}

fn after(messages: &[Message], max_tokens: f64, previous: &str) -> CompactionResult {
    run(
        messages,
        CompactionOptions {
            previous_summary: Some(previous.into()),
            ..options(max_tokens)
        },
    )
}

fn tokens(messages: &[Message]) -> f64 {
    estimate_tokens(messages, 0.0).expect("an estimate")
}

fn summary_of(result: &CompactionResult) -> String {
    result
        .summary
        .as_ref()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

/// The text blocks of a turn, or its string content.
fn text_of(message: &Message) -> String {
    match content(message) {
        Value::String(text) => text.to_string_lossy(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| kind(b) == "text")
            .map(|b| field_text(b, "text"))
            .collect(),
        _ => String::new(),
    }
}

fn field_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn kind(block: &Value) -> String {
    field_text(block, "type")
}

fn blocks_of(message: &Message) -> Vec<Value> {
    content(message)
        .as_array()
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn calls_of(message: &Message) -> Vec<Value> {
    member(message, "tool_calls")
        .as_array()
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn has_result(message: &Message) -> bool {
    blocks_of(message).iter().any(|b| kind(b) == "tool_result")
}

fn task_kept(messages: &[Message]) -> Option<&Message> {
    messages.iter().find(|m| is_task_turn(m))
}

fn all_system_free(messages: &[Message]) -> bool {
    messages.iter().all(|m| !role_is(m, "system"))
}

fn with_summary(result: &CompactionResult) -> Vec<Message> {
    let mut flat = Vec::new();
    if let Some(summary) = result.summary.as_ref().filter(|s| !s.is_empty()) {
        flat.push(message("system", summary.clone()));
    }
    flat.extend(result.messages.iter().cloned());
    flat
}

fn same(a: &[Message], b: &[Message]) {
    assert_eq!(listed(a), listed(b));
}

fn last(messages: &[Message]) -> &Message {
    messages.last().expect("a message")
}

// --- session-compaction.test.ts --------------------------------------------

fn hello() -> Vec<Message> {
    vec![user("Hello"), assistant("Hi there")]
}

#[test]
fn estimate_includes_system_prompt_overhead() {
    let without = tokens(&hello());
    let with = estimate_tokens(&hello(), 40000.0).expect("an estimate");
    assert!(with > without);
    assert_eq!(with - without, (40000.0_f64 / 4.0).ceil());
}

#[test]
fn estimate_is_zero_for_nothing() {
    assert_eq!(tokens(&[]), 0.0);
    assert_eq!(estimate_tokens(&[], 0.0).expect("an estimate"), 0.0);
}

#[test]
fn estimate_counts_only_the_system_prompt() {
    assert_eq!(estimate_tokens(&[], 4000.0).expect("an estimate"), 1000.0);
}

fn conversation(count: usize, chars: usize) -> Vec<Message> {
    (0..count)
        .map(|i| {
            if i.is_multiple_of(2) {
                user(pad_end(&format!("u{i}-"), chars, "x").as_str())
            } else {
                assistant(pad_end(&format!("a{i}-"), chars, "y").as_str())
            }
        })
        .collect()
}

#[test]
fn under_budget_is_untouched() {
    let messages = hello();
    let result = run(&messages, options(1000.0));
    assert!(!result.compacted);
    assert_eq!(result.stage_applied, None);
    same(&result.messages, &messages);
    assert!(result.summary.is_none());
}

#[test]
fn summarization_returns_system_free_messages_and_a_summary() {
    let messages = conversation(20, 400);
    let result = run(&messages, options(1500.0));
    assert!(result.compacted);
    assert_eq!(result.stage_applied, Some("summarization"));
    assert!(all_system_free(&result.messages));
    assert!(!summary_of(&result).is_empty());
    assert!(summary_of(&result).contains("Compacted conversation summary"));
    same(&result.messages, &messages[16..]);
}

#[test]
fn previous_summary_is_merged() {
    let result = after(&conversation(20, 400), 1500.0, "old summary");
    assert!(result.compacted);
    assert!(summary_of(&result).contains("old summary"));
    assert!(all_system_free(&result.messages));
}

#[test]
fn previous_summary_round_trips_without_compaction() {
    let messages = vec![user("short"), assistant("reply")];
    let result = after(&messages, 1000.0, "keep me");
    assert!(!result.compacted);
    assert_eq!(summary_of(&result), "keep me");
    same(&result.messages, &messages);
}

#[test]
fn previous_summary_counts_on_the_early_return() {
    let messages = vec![user("hi")];
    let with = after(&messages, 1000.0, &"s".repeat(400));
    let without = run(&messages, options(1000.0));
    assert!(with.original_tokens > without.original_tokens);
}

#[test]
fn hard_truncation_stays_system_free() {
    let tiny = vec![user("tiny user question"), assistant("tiny answer")];
    let mut messages = conversation(10, 2000);
    messages.extend(tiny.iter().cloned());
    let result = run(&messages, options(500.0));
    assert!(result.compacted);
    assert_eq!(result.stage_applied, Some("hard_truncation"));
    assert!(all_system_free(&result.messages));
    same(&result.messages, &tiny);
    assert!(!summary_of(&result).is_empty());
    assert!(result.final_tokens <= 500.0);
}

#[test]
fn rolling_summary_stays_bounded_across_compactions() {
    let mut rolling: Option<JsString> = None;
    let mut longest = 0;
    for _ in 0..35 {
        let result = run(
            &conversation(20, 400),
            CompactionOptions {
                previous_summary: rolling.clone(),
                ..options(1500.0)
            },
        );
        assert!(result.compacted);
        rolling = result.summary;
        let held = rolling.as_ref().expect("a summary");
        assert!(!held.is_empty());
        longest = longest.max(held.len());
    }
    let rolling = rolling.expect("a summary");
    assert!(rolling.len() <= MAX_ROLLING_SUMMARY_CHARS);
    assert!(longest <= MAX_ROLLING_SUMMARY_CHARS);
    assert!(rolling.to_string_lossy().contains("Original user request"));
}

#[test]
fn cap_preserves_head_and_tail() {
    let big = format!(
        "HEAD-Original user request: do the thing.{}TAIL-most recent summary detail.",
        "M".repeat(MAX_ROLLING_SUMMARY_CHARS * 2)
    );
    let capped = cap_rolling_summary(&big.as_str().into());
    assert!(capped.len() <= MAX_ROLLING_SUMMARY_CHARS);
    let capped = capped.to_string_lossy();
    assert!(capped.starts_with("HEAD-Original user request"));
    assert!(capped.ends_with("TAIL-most recent summary detail."));
    assert!(capped.contains("older summary detail truncated"));
}

#[test]
fn cap_leaves_short_summaries() {
    assert_eq!(cap_rolling_summary(&"keep me".into()), "keep me");
}

#[test]
fn an_oversized_summary_never_overruns_the_budget() {
    let max = 500.0;
    let huge = format!("Original user request:\n{}", "Z".repeat(500 * 4 * 3));
    let mut messages = conversation(8, 2000);
    messages.extend([
        user("tiny recent question"),
        assistant("tiny recent answer"),
    ]);
    let result = after(&messages, max, &huge);
    assert!(result.compacted);
    assert!(tokens(&with_summary(&result)) <= max);
    assert!(result.final_tokens <= max);
}

#[test]
fn a_fitting_message_survives_beside_the_summary() {
    let summary = format!("Original user request:\n{}", "S".repeat(1000));
    let mut messages = conversation(6, 3000);
    messages.push(user("small surviving message"));
    let result = after(&messages, 1000.0, &summary);
    assert!(result.compacted);
    assert!(!result.messages.is_empty());
    assert!(tokens(&with_summary(&result)) <= 1000.0);
}

fn tool_call_pair(id: &str, result_size: usize) -> [Message; 2] {
    let input = obj([("path", s("/x"))]);
    [
        calling("calling a tool", vec![call(id, "file_read", input)]),
        answering(id, "R".repeat(result_size).as_str()),
    ]
}

fn repaired(messages: &[Message]) -> Vec<Message> {
    drop_orphan_tool_messages(messages).expect("a repair")
}

#[test]
fn an_orphaned_tool_result_is_dropped() {
    let out = repaired(&[user("hi"), answering("orphan-1", "result with no call")]);
    assert_eq!(out.len(), 1);
    assert_eq!(content(&out[0]), &s("hi"));
}

#[test]
fn orphaned_tool_calls_are_stripped_and_text_kept() {
    let out = repaired(&[calling(
        "assistant reasoning text",
        vec![call("call-1", "file_read", obj([]))],
    )]);
    assert_eq!(out.len(), 1);
    assert!(role_is(&out[0], "assistant"));
    assert!(out[0].get("tool_calls").is_none());
    assert_eq!(content(&out[0]), &s("assistant reasoning text"));
}

#[test]
fn paired_tool_calls_stay() {
    let out = repaired(&tool_call_pair("paired-1", 20));
    assert_eq!(out.len(), 2);
    assert_eq!(calls_of(&out[0]).len(), 1);
}

fn assert_paired(messages: &[Message]) {
    let mut calls = Vec::new();
    let mut results = Vec::new();
    for m in messages {
        if role_is(m, "assistant") {
            calls.extend(calls_of(m).iter().map(|c| field_text(c, "id")));
        } else if role_is(m, "user") {
            results.extend(
                blocks_of(m)
                    .iter()
                    .filter(|b| kind(b) == "tool_result")
                    .map(|b| field_text(b, "tool_use_id")),
            );
        }
    }
    for id in &calls {
        assert!(results.contains(id), "call {id} has no result");
    }
    for id in &results {
        assert!(calls.contains(id), "result {id} has no call");
    }
}

#[test]
fn no_orphan_when_an_oversized_result_is_dropped() {
    let mut messages = conversation(6, 1500);
    messages.extend(tool_call_pair("tc-orphan", 8000));
    let result = run(&messages, options(500.0));
    assert!(result.compacted);
    assert_paired(&result.messages);
}

#[test]
fn no_orphan_when_an_oversized_call_is_dropped() {
    let mut messages = conversation(6, 1500);
    messages.push(calling(
        &"C".repeat(8000),
        vec![call("tc-mirror", "file_read", obj([]))],
    ));
    messages.push(answering("tc-mirror", "ok"));
    let result = run(&messages, options(500.0));
    assert!(result.compacted);
    assert_paired(&result.messages);
}

fn big_message(i: usize) -> Message {
    let text = format!("m{i} {}", "x".repeat(4_000));
    message(
        if i.is_multiple_of(2) {
            "user"
        } else {
            "assistant"
        },
        text.as_str(),
    )
}

#[test]
fn hard_timeout_is_recognised() {
    assert!(is_hard_timeout_error(
        r#"Call aborted: {"kind":"hard-timeout","scope":"call"}"#
    ));
    assert!(!is_hard_timeout_error("fetch failed"));
    // What is thrown that is neither an error nor a string has the message "".
    assert!(!is_hard_timeout_error(""));
}

#[test]
fn retry_halves_and_keeps_the_last_two() {
    let messages: Vec<Message> = (0_usize..24).map(big_message).collect();
    let before = tokens(&messages);
    let result = compact_for_retry(&messages, None).expect("compaction");
    assert!(result.compacted);
    assert!(result.final_tokens <= (before / 2.0).floor());
    let n = result.messages.len();
    assert_eq!(content(&result.messages[n - 1]), content(&messages[23]));
    assert_eq!(content(&result.messages[n - 2]), content(&messages[22]));
}

#[test]
fn retry_leaves_a_short_conversation() {
    let messages: Vec<Message> = (0_usize..4)
        .map(|i| {
            let role = if i.is_multiple_of(2) {
                "user"
            } else {
                "assistant"
            };
            message(role, format!("short {i}").as_str())
        })
        .collect();
    let result = compact_for_retry(&messages, None).expect("compaction");
    assert!(!result.compacted);
    assert_eq!(result.messages.len(), 4);
}

#[test]
fn observed_tokens_trigger() {
    let d = decide_compaction(CompactionDecisionInput {
        estimated_tokens: 20_000.0,
        observed_input_tokens: Some(60_000.0),
        context_window: 64_000.0,
        ..Default::default()
    });
    assert_eq!(d.token_estimate, 60_000.0);
    assert!(d.trigger);
}

#[test]
fn tool_schemas_count_and_leave_the_target() {
    let tool_tokens = tool_schema_tokens(30_000.0);
    assert_eq!(tool_tokens, 7_500.0);
    let window = 64_000.0_f64;
    let input = CompactionDecisionInput {
        estimated_tokens: (window * COMPACTION_TRIGGER_RATIO).floor() - 1_000.0,
        context_window: window,
        ..Default::default()
    };
    let d = decide_compaction(CompactionDecisionInput {
        tool_tokens: Some(tool_tokens),
        ..input
    });
    assert!(d.trigger);
    assert_eq!(
        d.max_tokens,
        (window * COMPACTION_TARGET_RATIO).floor() - tool_tokens
    );
    assert!(!decide_compaction(input).trigger);
}

#[test]
fn target_never_under_the_floor() {
    let d = decide_compaction(CompactionDecisionInput {
        estimated_tokens: 100_000.0,
        tool_tokens: Some(50_000.0),
        context_window: 16_000.0,
        ..Default::default()
    });
    assert_eq!(d.max_tokens, COMPACTION_TARGET_FLOOR_TOKENS);
}

#[test]
fn conversation_floor_share_holds() {
    let window = 64_000.0_f64;
    let tool_tokens = tool_schema_tokens(73_352.0);
    let input = CompactionDecisionInput {
        estimated_tokens: 40_000.0,
        tool_tokens: Some(tool_tokens),
        context_window: window,
        ..Default::default()
    };
    let d = decide_compaction(input);
    assert_eq!(
        d.max_tokens,
        (window * COMPACTION_CONVERSATION_FLOOR_RATIO).floor()
    );
    assert!(d.max_tokens > (window * COMPACTION_TARGET_RATIO).floor() - tool_tokens);
    assert!(d.tool_share_exceeded);
    assert!((d.tool_share - tool_tokens / window).abs() < 5e-6);
    let modest = decide_compaction(CompactionDecisionInput {
        tool_tokens: Some(5_000.0),
        ..input
    });
    assert_eq!(
        modest.max_tokens,
        (window * COMPACTION_TARGET_RATIO).floor() - 5_000.0
    );
    assert!(!modest.tool_share_exceeded);
}

fn body() -> String {
    "public class Foo { void Bar() { int x = 1; } }\n".repeat(900)
}

fn write_session() -> Vec<Message> {
    let mut msgs = vec![user("write the ten systems")];
    for i in 0..10 {
        let id = format!("w{i}");
        let input = obj([
            ("path", s(&format!("Assets/Modules/M/S{i}.cs"))),
            ("content", s(&body())),
        ]);
        msgs.push(calling("", vec![call(&id, "file_write", input)]));
        msgs.push(user(Value::Array(vec![
            result_block(&id, "Wrote file"),
            text_block("state: executing"),
        ])));
    }
    msgs
}

#[test]
fn tool_call_arguments_and_images_are_counted() {
    let body = body();
    let input = obj([("path", s("a")), ("content", s(&body))]);
    let calls = [calling("", vec![call("w", "file_write", input)])];
    assert!(tokens(&calls) > len16(&body) as f64 / 5.0);
    let picture = [user(Value::Array(vec![image_data("AAAA")]))];
    assert!(tokens(&picture) >= 1_000.0);
}

fn assert_calls_answered(messages: &[Message]) {
    for (i, m) in messages.iter().enumerate() {
        if !role_is(m, "assistant") {
            continue;
        }
        for tc in calls_of(m) {
            let next = &messages[i + 1];
            let id = field_text(&tc, "id");
            assert!(
                blocks_of(next)
                    .iter()
                    .any(|b| kind(b) == "tool_result" && field_text(b, "tool_use_id") == id),
                "call {id} is not answered by the next message"
            );
        }
    }
}

#[test]
fn write_heavy_session_compacts_at_stage_one() {
    let msgs = write_session();
    let max = 76_800.0;
    assert!(tokens(&msgs) > max);
    let result = run(&msgs, options(max));
    assert!(result.compacted);
    assert_eq!(result.stage_applied, Some("tool_result_compaction"));
    assert!(result.final_tokens <= max);
    for m in &result.messages {
        for tc in calls_of(m) {
            let input = tc.get("input").expect("an input");
            assert!(input.as_object().is_some() || input.as_array().is_some());
        }
    }
    assert_calls_answered(&result.messages);
    same(
        &result.messages[result.messages.len() - 4..],
        &msgs[msgs.len() - 4..],
    );
}

fn read_session() -> Vec<Message> {
    let big = "x".repeat(40_000);
    let mut msgs = vec![user("please refactor the thing")];
    for i in 0..6 {
        let id = format!("t{i}");
        let input = obj([("path", s(&format!("f{i}.cs")))]);
        msgs.push(calling("", vec![call(&id, "file_read", input)]));
        msgs.push(answering(&id, big.as_str()));
    }
    msgs.push(assistant("done reading"));
    msgs
}

fn assert_sendable(messages: &[Message]) {
    assert!(role_is(&messages[0], "user"));
    for m in messages {
        if role_is(m, "assistant") && calls_of(m).is_empty() {
            assert!(!text_of(m).trim().is_empty(), "an empty assistant turn");
        }
    }
    assert_calls_answered(messages);
}

#[test]
fn six_big_reads_come_out_sendable() {
    for max in [9_000.0, 30_000.0] {
        let result = run(&read_session(), options(max));
        assert!(result.compacted);
        assert!(result.final_tokens <= max);
        assert_sendable(&result.messages);
        same(
            std::slice::from_ref(last(&result.messages)),
            &[assistant("done reading")],
        );
    }
}

#[test]
fn an_oversized_newest_user_message_is_truncated() {
    let pasted = format!("here is the log:\n{}", "E".repeat(60_000));
    let mut msgs = conversation(6, 2_000);
    msgs.push(user(pasted.as_str()));
    let result = run(&msgs, options(2_000.0));
    assert!(result.final_tokens <= 2_000.0);
    let newest = last(&result.messages);
    assert!(role_is(newest, "user"));
    assert!(text_of(newest).starts_with("here is the log:"));
}

#[test]
fn the_newest_request_survives_summarization() {
    let mut msgs = vec![
        user("first request"),
        assistant("first answer"),
        user("the CURRENT request, verbatim"),
    ];
    for i in 0..8 {
        let id = format!("s{i}");
        let input = obj([("path", s("a"))]);
        msgs.push(calling(
            &format!("step {i}"),
            vec![call(&id, "file_read", input)],
        ));
        msgs.push(answering(&id, "R".repeat(8_000).as_str()));
    }
    let result = keeping(&msgs, 3_000.0, 2);
    assert!(
        result
            .messages
            .iter()
            .any(|m| content(m) == &s("the CURRENT request, verbatim"))
    );
    assert_sendable(&result.messages);
}

// --- pinned-share and unshrinkable -----------------------------------------

const BUDGET: f64 = COMPACTION_TARGET_FLOOR_TOKENS;

fn tool_pairs(prefix: &str, count: usize, result_chars: usize) -> Vec<Message> {
    let mut out = Vec::new();
    for i in 0..count {
        let id = format!("{prefix}-{i}");
        let input = obj([("path", s(&format!("src/{id}.ts")))]);
        out.push(calling("", vec![call(&id, "file_read", input)]));
        let held = pad_end(&format!("{id}: "), result_chars, "r");
        out.push(answering(&id, held.as_str()));
    }
    out
}

/// The task, some work, then the newest group: the two turns stage 4 pins.
fn pinned_history(task: Message, said: &str, newest: Vec<Message>) -> Vec<Message> {
    let mut out = vec![task];
    out.extend(tool_pairs("a", 6, 400));
    out.push(assistant(said));
    out.extend(newest);
    out
}

const CRANE_TASK: &str =
    "Compare the harbour crane layouts in these captures and list every crane that moved.";

fn crane_history(task: Message, newest: Vec<Message>) -> Vec<Message> {
    pinned_history(task, "Read the layout; comparing next.", newest)
}

fn screenshot_call(id: &str, held: impl Into<Value>) -> Vec<Message> {
    vec![
        calling("", vec![call(id, "unity_screenshot", obj([]))]),
        answering(id, held),
    ]
}

fn newest_result(messages: &[Message]) -> Vec<Message> {
    let at = messages
        .iter()
        .rposition(has_result)
        .expect("a tool result");
    messages[at - 1..=at].to_vec()
}

fn long_crane_log() -> String {
    "crane 7 moved two berths west; ".repeat(8_000)
}

fn inner_of(result_turn: &Message) -> Vec<Value> {
    blocks_of(result_turn)[0]
        .get("content")
        .and_then(Value::as_array)
        .expect("array content")
        .to_vec()
}

#[test]
fn six_screenshots_keep_more_than_one() {
    let mut held = vec![text_block("six views of the harbour")];
    held.extend((1..=6).map(|n| image(&n.to_string())));
    let newest = screenshot_call("shot", Value::Array(held));
    let history = crane_history(task_turn(CRANE_TASK), newest);
    let result = keeping(&history, BUDGET, 4);

    assert_eq!(result.stage_applied, Some("hard_truncation"));
    assert!(result.final_tokens <= BUDGET);
    let inner = inner_of(&newest_result(&result.messages)[1]);
    assert!(inner.iter().filter(|b| kind(b) == "image").count() > 1);
    assert!(
        result.final_tokens > BUDGET / 2.0,
        "the budget is used, not left mostly empty"
    );
    let task = task_kept(&result.messages).expect("the task turn");
    assert_eq!(content(task), &s(CRANE_TASK));
}

#[test]
fn what_a_small_task_leaves_passes_to_the_long_result() {
    let newest = screenshot_call("log", long_crane_log().as_str());
    let history = crane_history(task_turn(CRANE_TASK), newest);
    let result = keeping(&history, BUDGET, 4);

    assert!(result.final_tokens <= BUDGET);
    let task = task_kept(&result.messages).expect("the task turn");
    assert_eq!(content(task), &s(CRANE_TASK));
    let kept = newest_result(&result.messages);
    assert_eq!(field_text(&blocks_of(&kept[1])[0], "tool_use_id"), "log");
    assert!(tokens(&kept) > BUDGET / 2.0);
}

#[test]
fn two_long_pinned_turns_share() {
    let long_task = format!("{CRANE_TASK}\n{}", "berth survey row; ".repeat(8_000));
    let newest = screenshot_call("log", long_crane_log().as_str());
    let history = crane_history(task_turn(long_task.as_str()), newest);
    let result = keeping(&history, BUDGET, 4);

    assert!(result.final_tokens <= BUDGET);
    let task = task_kept(&result.messages).expect("the task turn");
    assert!(text_of(task).starts_with(CRANE_TASK));
    assert!(tokens(std::slice::from_ref(task)) > BUDGET / 5.0);
    assert!(tokens(&newest_result(&result.messages)) > BUDGET / 5.0);
}

fn crane_after(budget: f64, summary: &str) -> CompactionResult {
    let newest = screenshot_call("log", long_crane_log().as_str());
    run(
        &crane_history(task_turn(CRANE_TASK), newest),
        CompactionOptions {
            preserve_recent: Some(4),
            previous_summary: Some(summary.into()),
            ..options(budget)
        },
    )
}

#[test]
fn a_small_summary_stays_whole() {
    let summary = "Earlier: the crane survey started at berth 1.";
    let result = crane_after(BUDGET, summary);
    assert!(result.final_tokens <= BUDGET);
    assert!(summary_of(&result).contains(summary));
    assert!(tokens(&newest_result(&result.messages)) > BUDGET / 2.0);
}

#[test]
fn a_full_summary_keeps_half() {
    let budget = 4_000.0;
    let result = crane_after(budget, &"Earlier survey detail. ".repeat(520));
    assert!(result.final_tokens <= budget);
    let held = [message("system", summary_of(&result).as_str())];
    assert!(tokens(&held) >= budget / 2.0 - 50.0);
    assert!(tokens(&newest_result(&result.messages)) <= budget / 2.0);
}

const SHELF_TASK: &str =
    "Match the reading-room floor plan to these sketches and list every shelf that moved.";

fn shelf_run(task: Message, newest: Vec<Message>) -> CompactionResult {
    let history = pinned_history(task, "Read the plan; comparing next.", newest);
    keeping(&history, BUDGET, 4)
}

fn shelf_task(text: &str, images: usize) -> Message {
    let mut blocks = vec![text_block(text)];
    blocks.extend((1..=images).map(|n| image(&n.to_string())));
    task_turn(Value::Array(blocks))
}

#[test]
fn five_images_fit_as_notes_and_images() {
    let result = shelf_run(shelf_task(SHELF_TASK, 5), tool_pairs("z", 1, 400));
    assert_eq!(result.stage_applied, Some("hard_truncation"));
    assert!(result.final_tokens <= BUDGET);
    let kept = task_kept(&result.messages).expect("the task turn is in the history");
    let blocks = blocks_of(kept);
    assert_eq!(blocks[0], text_block(SHELF_TASK));
    let shape: Vec<String> = blocks[1..]
        .iter()
        .map(|b| {
            if kind(b) == "image" {
                "image".to_string()
            } else {
                field_text(b, "text")
            }
        })
        .collect();
    let notes: Vec<&String> = shape.iter().filter(|x| *x != "image").collect();
    assert!(!notes.is_empty());
    assert_eq!(shape.len(), 5);
    for (i, note) in shape[..notes.len()].iter().enumerate() {
        assert_eq!(note, &image_note(i + 1, 5));
    }
    assert!(shape[notes.len()..].iter().all(|x| x == "image"));
    assert!(
        shape.iter().any(|x| x == "image"),
        "at least one image survives"
    );
}

#[test]
fn the_newest_images_are_kept() {
    let result = shelf_run(shelf_task(SHELF_TASK, 5), tool_pairs("z", 1, 400));
    let tags: Vec<String> = blocks_of(task_kept(&result.messages).expect("the task turn"))
        .iter()
        .filter(|b| kind(b) == "image")
        .map(|b| {
            let data = field_text(b.get("source").expect("a source"), "data");
            data.chars().last().expect("a tag").to_string()
        })
        .collect();
    assert_eq!(tags.last().map(String::as_str), Some("5"));
    let mut sorted = tags.clone();
    sorted.sort();
    assert_eq!(tags, sorted);
}

#[test]
fn image_notes_survive_the_text_cut() {
    let long_task = format!("{SHELF_TASK}\n{}", "shelf row moved; ".repeat(4_000));
    let result = shelf_run(shelf_task(&long_task, 3), tool_pairs("z", 1, 400));
    assert!(result.final_tokens <= BUDGET);
    let blocks = blocks_of(task_kept(&result.messages).expect("the task turn"));
    let notes: Vec<Value> = (1..=3)
        .map(|n| text_block(image_note(n, 3).as_str()))
        .collect();
    assert_eq!(&blocks[1..], notes.as_slice());
    assert!(field_text(&blocks[0], "text").starts_with(SHELF_TASK));
}

#[test]
fn a_long_array_result_is_cut() {
    let held = vec![text_block("log line ".repeat(30_000).as_str())];
    let result = shelf_run(
        task_turn(SHELF_TASK),
        screenshot_call("shot", Value::Array(held)),
    );
    assert!(result.final_tokens <= BUDGET);
    let task = task_kept(&result.messages).expect("the task turn");
    assert_eq!(content(task), &s(SHELF_TASK));
    let turn = result
        .messages
        .iter()
        .rfind(|m| has_result(m))
        .expect("a result turn");
    assert_eq!(field_text(&blocks_of(turn)[0], "tool_use_id"), "shot");
}

#[test]
fn six_screenshots_in_a_result_become_notes() {
    let mut held = vec![text_block("six views of the reading room")];
    held.extend((1..=6).map(|n| image(&n.to_string())));
    let result = shelf_run(
        task_turn(SHELF_TASK),
        screenshot_call("shot", Value::Array(held)),
    );
    assert!(result.final_tokens <= BUDGET);
    let turn = result
        .messages
        .iter()
        .rfind(|m| has_result(m))
        .expect("a result turn");
    let inner = inner_of(turn);
    assert_eq!(inner[1], text_block(image_note(1, 6).as_str()));
    assert_eq!(inner.len(), 7);
}

#[test]
fn a_huge_tool_use_block_fits() {
    let input = obj([("path", s("a.cs")), ("content", s(&"x".repeat(200_000)))]);
    let block = obj([
        ("type", s("tool_use")),
        ("id", s("w")),
        ("name", s("file_write")),
        ("input", input),
    ]);
    let newest = vec![assistant(Value::Array(vec![block])), answering("w", "ok")];
    let result = shelf_run(task_turn(SHELF_TASK), newest);
    assert!(result.final_tokens <= BUDGET);
    let task = task_kept(&result.messages).expect("the task turn");
    assert_eq!(content(task), &s(SHELF_TASK));
}

#[test]
fn an_input_of_many_small_keys_fits() {
    let mut input = Object::new();
    for i in 0..12_000 {
        input.insert(format!("k{i}"), "v");
    }
    let newest = vec![
        calling("", vec![call("m", "batch_edit", Value::Object(input))]),
        answering("m", "ok"),
    ];
    let result = shelf_run(task_turn(SHELF_TASK), newest);
    assert!(result.final_tokens <= BUDGET);
    assert!(
        result
            .messages
            .iter()
            .any(|m| role_is(m, "assistant") && !calls_of(m).is_empty()),
        "the call stays paired with its result"
    );
}

// --- task-turn -------------------------------------------------------------

const TASK: &str = "Rename the library loan columns to the new catalogue names and keep the old CSV export working.";
const GATE: &str =
    "You stopped without finishing. Continue the task: run the remaining steps, then report.";

#[derive(Clone, Copy)]
enum Gate {
    Plain,
    System,
}

fn gated(task: Message, gate: Gate) -> Vec<Message> {
    let mut messages = vec![task];
    messages.extend(tool_pairs("a", 15, 400));
    messages.push(assistant("First pass done; checking the export next."));
    match gate {
        Gate::Plain => messages.push(user(GATE)),
        Gate::System => push_system_turn(&mut messages, GATE),
    }
    messages.extend(tool_pairs("b", 15, 400));
    messages
}

fn user_texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| role_is(m, "user"))
        .map(text_of)
        .filter(|t| !t.is_empty())
        .collect()
}

fn has(texts: &[String], text: &str) -> bool {
    texts.iter().any(|t| t == text)
}

#[test]
fn stage_two_keeps_the_task_turn() {
    let result = keeping(&gated(task_turn(TASK), Gate::Plain), 1500.0, 6);
    assert_eq!(result.stage_applied, Some("summarization"));
    let kept = task_kept(&result.messages).expect("the task turn is in the history");
    assert_eq!(content(kept), &s(TASK));
    assert!(!has(&user_texts(&result.messages), GATE));
}

#[test]
fn stage_four_pins_the_task_turn() {
    let result = run(
        &gated(task_turn(TASK), Gate::Plain),
        CompactionOptions {
            preserve_recent: Some(40),
            max_groups: Some(40),
            ..options(400.0)
        },
    );
    assert_eq!(result.stage_applied, Some("hard_truncation"));
    let kept = task_kept(&result.messages).expect("the task turn");
    assert_eq!(content(kept), &s(TASK));
    assert!(result.final_tokens <= 400.0);
}

#[test]
fn a_newer_task_turn_is_the_one_kept() {
    let follow_up = "Also keep the legacy column names as aliases for one release.";
    let mut messages = gated(task_turn(TASK), Gate::Plain);
    messages.push(task_turn(follow_up));
    messages.extend(tool_pairs("c", 8, 400));
    let result = keeping(&messages, 1500.0, 6);
    let kept = task_kept(&result.messages).expect("a task turn");
    assert_eq!(content(kept), &s(follow_up));
}

#[test]
fn a_system_turn_gate_is_not_the_task() {
    let result = keeping(&gated(user(TASK), Gate::System), 1500.0, 6);
    assert_eq!(result.stage_applied, Some("summarization"));
    let texts = user_texts(&result.messages);
    assert!(has(&texts, TASK));
    assert!(!has(&texts, GATE));
}

#[test]
fn an_unmarked_history_keeps_the_newest_written_turn() {
    let result = keeping(&gated(user(TASK), Gate::Plain), 1500.0, 6);
    assert_eq!(result.stage_applied, Some("summarization"));
    let texts = user_texts(&result.messages);
    assert!(has(&texts, GATE));
    assert!(!has(&texts, TASK));
}

#[test]
fn a_repaired_history_keeps_the_task_mark() {
    let input = obj([("path", s("src/export.ts"))]);
    let mut messages = vec![
        task_turn("What does the loan register export look like today?"),
        calling("", vec![call("lost-0", "file_read", input)]),
        task_turn(TASK),
    ];
    messages.extend(gated(task_turn("unused"), Gate::Plain).into_iter().skip(1));
    let repaired = normalize_conversation(&messages)
        .expect("a conversation")
        .expect("the fold ran");
    let marked: Vec<String> = repaired
        .iter()
        .filter(|m| is_task_turn(m))
        .map(text_of)
        .collect();
    assert!(has(&marked, TASK));

    let result = keeping(&repaired, 1500.0, 6);
    assert_eq!(result.stage_applied, Some("summarization"));
    let kept: Vec<Value> = result
        .messages
        .iter()
        .filter(|m| is_task_turn(m))
        .map(|m| content(m).clone())
        .collect();
    assert_eq!(kept, vec![s(TASK)]);
    assert!(!has(&user_texts(&result.messages), GATE));
}

#[test]
fn a_long_text_task_is_shortened() {
    let long_task = pad_end(&format!("{TASK} "), 12_000, "detail ");
    let history = gated(task_turn(long_task.as_str()), Gate::Plain);
    let result = keeping(&history, 1500.0, 6);
    assert_eq!(result.stage_applied, Some("hard_truncation"));
    assert!(result.final_tokens <= 1500.0);
    let kept = task_kept(&result.messages).expect("the shortened task keeps its mark");
    assert!(text_of(kept).starts_with(TASK));
    assert!(text_of(kept).contains("truncated to fit the context window"));
    assert!(!has(&user_texts(&result.messages), GATE));
}

fn picture_task() -> Message {
    task_turn(Value::Array(vec![
        text_block(TASK),
        image_data("iVBORw0KGgo="),
    ]))
}

fn has_image(message: &Message) -> bool {
    blocks_of(message).iter().any(|b| kind(b) == "image")
}

#[test]
fn an_image_task_that_fits_is_whole() {
    let result = keeping(&gated(picture_task(), Gate::Plain), 3000.0, 6);
    assert!(result.final_tokens <= 3000.0);
    let kept = task_kept(&result.messages).expect("the task turn");
    assert!(has_image(kept));
    assert_eq!(text_of(kept), TASK);
}

#[test]
fn an_image_task_over_budget_gets_a_note() {
    let result = keeping(&gated(picture_task(), Gate::Plain), 1000.0, 6);
    assert_eq!(result.stage_applied, Some("hard_truncation"));
    assert!(result.final_tokens <= 1000.0);
    let kept = task_kept(&result.messages).expect("the task turn");
    assert!(!has_image(kept));
    assert_eq!(text_of(kept), format!("{TASK}{}", image_note(1, 1)));
    assert!(tokens(std::slice::from_ref(kept)) < 1600.0);
}

// --- task-turn.live --------------------------------------------------------

/// `MAX_TOKENS_CONTINUATION_GATE` of `orchestrator-loop-shared.ts`.
const CONTINUATION_GATE: &str = "Your previous response was cut off due to output length limits. Continue exactly where you left off.";

/// One provider call: what was sent.
struct Sent {
    messages: Vec<Message>,
    system_prompt: String,
}

/// The session of the run, with `maybeCompactSession` standing in for the orchestrator's.
struct Run {
    messages: Vec<Message>,
    summary: Option<JsString>,
    observed: Option<f64>,
    sent: Vec<Sent>,
}

impl Run {
    fn call(&mut self) {
        if let Some(normal) = normalize_conversation(&self.messages).expect("a conversation") {
            self.messages = normal;
        }
        let prompt_chars = self.summary.as_ref().map_or(0, JsString::len);
        let decision = decide_compaction(CompactionDecisionInput {
            estimated_tokens: estimate_tokens(&self.messages, prompt_chars as f64)
                .expect("an estimate"),
            tool_tokens: Some(tool_schema_tokens(200.0)),
            observed_input_tokens: self.observed,
            context_window: 16_000.0,
        });
        if decision.trigger {
            let result = run(
                &self.messages,
                CompactionOptions {
                    max_tokens: decision.max_tokens,
                    preserve_recent: Some(4),
                    max_groups: Some(20),
                    previous_summary: self.summary.clone(),
                },
            );
            if result.compacted {
                self.messages = result.messages;
                if result.summary.is_some() {
                    self.summary = result.summary;
                }
                self.observed = None;
            }
        }
        self.sent.push(Sent {
            messages: self.messages.clone(),
            system_prompt: self
                .summary
                .as_ref()
                .map(JsString::to_string_lossy)
                .unwrap_or_default(),
        });
    }
}

#[test]
fn the_run_keeps_the_task_not_the_continuation_gate() {
    const BEFORE: usize = 3;
    const AFTER: usize = 12;
    let task =
        "Audit the library loans: list every overdue loan that overlaps a reading-room booking.";
    let note = "Cross-checking the loan row against the booking table; ".repeat(80);
    let usage = parse(r#"{"inputTokens":100}"#);
    let input_tokens = usage.get("inputTokens").and_then(Value::as_number);

    let mut live = Run {
        messages: vec![task_turn(task)],
        summary: None,
        observed: None,
        sent: Vec::new(),
    };
    let mut step = 0;
    loop {
        live.call();
        step += 1;
        live.observed = input_tokens;
        if step == BEFORE + 1 {
            live.messages.push(assistant(
                "Partial findings so far: loans 1-3 checked, two overlaps",
            ));
            push_system_turn(&mut live.messages, CONTINUATION_GATE);
            continue;
        }
        if step > BEFORE + 1 + AFTER {
            break;
        }
        let id = format!("loan-{step}");
        let input = obj([("loan", Value::from(step as f64))]);
        live.messages.push(calling(
            &format!("{note}loan {step}."),
            vec![call(&id, "loan_lookup", input)],
        ));
        let held = format!("loan {step}: due back day 0{step}");
        live.messages.push(answering(&id, held.as_str()));
    }

    let calls = &live.sent;
    assert!(step > BEFORE + 1 + AFTER);
    let gate_call = calls
        .iter()
        .position(|c| c.messages.iter().any(|m| text_of(m) == CONTINUATION_GATE))
        .expect("the continuation gate reached the provider");
    assert!(gate_call > 0);
    let compacted = calls
        .iter()
        .position(|c| c.system_prompt.contains("Compacted conversation summary"))
        .expect("a call carried a compaction summary");
    assert!(
        compacted > gate_call,
        "no call after the gate carried a compaction summary"
    );
    assert!(
        calls.len() - compacted > 1,
        "calls ran on the compacted history"
    );
    let longest = calls.iter().map(|c| c.messages.len()).max().unwrap_or(0);
    assert!(
        longest < 40,
        "the history stayed under the message-count trim"
    );

    for (i, sent) in calls.iter().enumerate().skip(compacted) {
        let texts = user_texts(&sent.messages);
        assert!(has(&texts, task), "call {i} keeps the task verbatim");
        assert!(
            !has(&texts, CONTINUATION_GATE),
            "call {i} does not keep the gate in the task's place"
        );
        assert!(role_is(&sent.messages[0], "user"), "call {i} head role");
    }
}
