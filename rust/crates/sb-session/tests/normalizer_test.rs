//! `agents/conversation-normalizer.test.ts` and, of `conversation-normalizer.providers.test.ts`,
//! the case that needs no provider adapter.

#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_session::agents::conversation_normalizer::{
    INTERRUPTED_TOOL_RESULT, normalize_conversation,
};
use sb_session::agents::message::{
    Message, assistant, interpolated, object, text_block, trimmed_len, user,
};
use sb_session::agents::orchestrator_session_manager_task_turn::{is_task_turn, task_turn};
use support::{listed, messages, parse};

fn text(t: &str) -> Value {
    text_block(t)
}

fn result_with(id: &str, content: &str) -> Value {
    Value::Object(object([
        ("type", "tool_result".into()),
        ("tool_use_id", id.into()),
        ("content", content.into()),
    ]))
}

fn result(id: &str) -> Value {
    result_with(id, &format!("res-{id}"))
}

fn call(ids: &[&str]) -> Message {
    let calls = ids
        .iter()
        .map(|id| {
            Value::Object(object([
                ("id", (*id).into()),
                ("name", "file_read".into()),
                ("input", Value::Object(object([("path", (*id).into())]))),
            ]))
        })
        .collect();
    Rc::new(object([
        ("role", "assistant".into()),
        ("content", "".into()),
        ("tool_calls", Value::Array(calls)),
    ]))
}

fn blocks(list: Vec<Value>) -> Value {
    Value::Array(list)
}

fn field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn role(m: &Message) -> String {
    m.get("role")
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn content(m: &Message) -> Value {
    m.get("content").cloned().unwrap_or(Value::Undefined)
}

fn array(value: &Value) -> Vec<Value> {
    value.as_array().expect("an array").to_vec()
}

/// The repaired list, or the given one where the original returns it as it is.
fn normalize(input: &[Message]) -> Vec<Message> {
    normalize_conversation(input)
        .unwrap()
        .unwrap_or_else(|| input.to_vec())
}

/// `expect(normalizeConversation(input)).toBe(input)`.
fn unchanged(input: &[Message]) -> bool {
    normalize_conversation(input).unwrap().is_none()
}

fn blocks_count(m: &Message) -> usize {
    match &content(m) {
        Value::Array(list) => list.len(),
        Value::String(s) => trimmed_len(s),
        _ => 0,
    }
}

/// The contract every provider needs.
fn assert_contract(messages: &[Message], at: &str) {
    let Some(first) = messages.first() else {
        return;
    };
    assert_eq!(role(first), "user", "{at}");
    let mut answered = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if role(m) != "assistant" {
            continue;
        }
        let calls = m.get("tool_calls").map(array).unwrap_or_default();
        if calls.is_empty() {
            let said = interpolated(&content(m)).unwrap();
            assert!(trimmed_len(&said) > 0, "empty assistant turn at {i} {at}");
            continue;
        }
        let next = messages.get(i + 1);
        assert_eq!(
            next.map(role).as_deref(),
            Some("user"),
            "tool_use at {i} unanswered {at}"
        );
        let answer = array(&content(next.unwrap()));
        let mut ids: Vec<String> = calls.iter().map(|c| field(c, "id")).collect();
        ids.sort();
        ids.dedup();
        // Every call answered, results first; their order among themselves is free.
        let mut leading: Vec<String> = answer
            .iter()
            .take(ids.len())
            .map(|b| match field(b, "type").as_str() {
                "tool_result" => field(b, "tool_use_id"),
                other => format!("<{other}>"),
            })
            .collect();
        leading.sort();
        assert_eq!(leading, ids, "{at}");
        answered.push(i + 1);
    }
    for (i, m) in messages.iter().enumerate() {
        if role(m) != "user" {
            continue;
        }
        assert!(blocks_count(m) > 0, "empty user turn at {i} {at}");
        let Value::Array(list) = &content(m) else {
            continue;
        };
        let results = list
            .iter()
            .filter(|b| field(b, "type") == "tool_result")
            .count();
        if answered.contains(&i) {
            assert!(
                list.iter()
                    .skip(results)
                    .all(|b| field(b, "type") != "tool_result"),
                "a result behind other content at {i} {at}"
            );
        } else {
            assert_eq!(results, 0, "orphan tool_result at {i} {at}");
        }
    }
}

fn said(messages: &[Message]) -> String {
    json::stringify(&listed(messages)).unwrap()
}

#[test]
fn a_tool_use_left_dangling_by_a_throw_gets_an_interrupted_result() {
    let out = normalize(&[
        user("plan first"),
        call(&["sp1"]),
        assistant("error: message too long"),
    ]);
    assert_contract(&out, "");
    let block = array(&content(&out[2]))[0].clone();
    assert_eq!(field(&block, "tool_use_id"), "sp1");
    assert_eq!(field(&block, "content"), INTERRUPTED_TOOL_RESULT);
    assert_eq!(block.get("is_error"), Some(&Value::Bool(true)));
}

#[test]
fn gate_text_between_tool_use_and_tool_result_is_moved_behind_the_result() {
    let out = normalize(&[
        user("go"),
        call(&["r7"]),
        user("[READ-ONLY STREAK] stop reading"),
        user(blocks(vec![result("r7")])),
    ]);
    assert_contract(&out, "");
    assert_eq!(out.len(), 3);
    assert_eq!(
        content(&out[2]),
        blocks(vec![result("r7"), text("[READ-ONLY STREAK] stop reading")])
    );
}

#[test]
fn text_blocks_ahead_of_the_results_are_reordered_behind_them() {
    let out = normalize(&[
        user("go"),
        call(&["a", "b"]),
        user(blocks(vec![text("reflect"), result("b"), result("a")])),
    ]);
    assert_contract(&out, "");
    assert_eq!(
        content(&out[2]),
        blocks(vec![result("a"), result("b"), text("reflect")])
    );
}

#[test]
fn an_orphan_result_at_the_head_becomes_text_and_an_assistant_head_gets_a_user_note() {
    let orphan_head = normalize(&[user(blocks(vec![result("t5")])), assistant("done")]);
    assert_contract(&orphan_head, "");
    assert!(said(&orphan_head).contains("res-t5"));
    let assistant_head = normalize(&[assistant(""), assistant("done reading")]);
    assert_contract(&assistant_head, "");
    assert_eq!(
        assistant_head.iter().map(role).collect::<Vec<_>>(),
        ["user", "assistant"]
    );
}

#[test]
fn tolerates_a_null_content_from_a_restored_session_file() {
    let out = normalize(&[user(Value::Null), call(&["a"]), user(Value::Null)]);
    assert_contract(&out, "");
}

#[test]
fn returns_the_same_array_when_the_conversation_is_already_valid() {
    let valid = [
        user("go"),
        call(&["a"]),
        user(blocks(vec![result("a"), text("state")])),
        assistant("ok"),
    ];
    assert!(unchanged(&valid));
}

#[test]
fn a_task_turn_in_front_of_the_follower_follows_the_answer_as_its_own_turn() {
    let person = task_turn("new request");
    let out = normalize(&[
        task_turn("old request"),
        assistant("done"),
        call(&["a"]),
        person.clone(),
        user(blocks(vec![result_with("a", "ok"), text("[VERIFY] gate")])),
    ]);
    assert_contract(&out, "");
    // The gate note stays on the result turn; the person's turn comes after it, unchanged.
    assert_eq!(
        content(&out[3]),
        blocks(vec![result_with("a", "ok"), text("[VERIFY] gate")])
    );
    assert!(Rc::ptr_eq(&out[4], &person));
    assert_eq!(out.len(), 5);
    assert!(unchanged(&out));
}

#[test]
fn an_unmarked_turn_is_folded_as_orc5_pins() {
    let out = normalize(&[
        task_turn("go"),
        call(&["a"]),
        user("new request"),
        user(blocks(vec![result("a")])),
    ]);
    assert_contract(&out, "");
    assert_eq!(out.len(), 3);
    assert_eq!(
        content(&out[2]),
        blocks(vec![result("a"), text("new request")])
    );
}

#[test]
fn a_task_turn_that_holds_the_calls_result_still_answers_the_call() {
    let out = normalize(&[
        task_turn("go"),
        call(&["a"]),
        task_turn(blocks(vec![text("see this"), result("a")])),
    ]);
    assert_contract(&out, "");
    assert_eq!(out.len(), 3);
    assert_eq!(
        content(&out[2]),
        blocks(vec![result("a"), text("see this")])
    );
}

#[test]
fn a_task_turn_that_holds_another_calls_result_stays_its_own_turn() {
    let out = normalize(&[
        task_turn("go"),
        call(&["a"]),
        task_turn(blocks(vec![text("new request"), result("gone-1")])),
        user(blocks(vec![result("a")])),
    ]);
    assert_contract(&out, "");
    assert_eq!(
        out.iter().map(role).collect::<Vec<_>>(),
        ["user", "assistant", "user", "user"]
    );
    assert_eq!(content(&out[2]), blocks(vec![result("a")]));
    assert!(is_task_turn(&out[3]));
    let kept = array(&content(&out[3]));
    assert_eq!(kept[0], text("new request"));
    assert_eq!(field(&kept[1], "type"), "text");
    assert!(field(&kept[1], "text").contains("res-gone-1"));
    assert!(unchanged(&out));
}

/// The original's generator: `mulberry32`.
struct Prng(u32);

impl Prng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let a = self.0;
        let mut t = a;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    /// `Math.floor(rand() * n)`.
    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }
}

fn build(rand: &mut Prng) -> Vec<Message> {
    let mut msgs = vec![user("u-0")];
    let mut n = 0;
    let mut count = || {
        n += 1;
        n
    };
    let turns = 2 + rand.below(10);
    for _ in 0..turns {
        let kind = rand.next();
        if kind < 0.55 {
            let ids: Vec<String> = (0..1 + rand.below(3))
                .map(|_| format!("c{}", count()))
                .collect();
            msgs.push(call(&ids.iter().map(String::as_str).collect::<Vec<_>>()));
            let mut list: Vec<Value> = ids.iter().map(|id| result(id)).collect();
            if rand.next() < 0.4 {
                list.push(text(&format!("note-{}", count())));
            }
            msgs.push(user(blocks(list)));
        } else if kind < 0.8 {
            msgs.push(assistant(format!("a-{}", count()).as_str()));
            msgs.push(user(format!("u-{}", count()).as_str()));
        } else {
            msgs.push(user(format!("u-{}", count()).as_str()));
        }
    }
    msgs
}

/// The blocks of a user message whose content is a list.
fn user_blocks(m: &Message) -> Option<Vec<Value>> {
    match &content(m) {
        Value::Array(list) if role(m) == "user" => Some(list.clone()),
        _ => None,
    }
}

fn mutate(msgs: &[Message], rand: &mut Prng) -> Vec<Message> {
    let mut out = msgs.to_vec();
    let steps = 1 + rand.below(4);
    let mut s = 0;
    while s < steps && !out.is_empty() {
        let op = rand.below(8);
        let i = rand.below(out.len());
        let m = out[i].clone();
        match op {
            // A lost message (throw / stream death / compaction).
            0 => {
                out.remove(i);
            }
            // A gate inserted anywhere.
            1 => out.insert(i, user(format!("gate-{s}-{i}").as_str())),
            // A persistence / trim cut at an arbitrary index.
            2 => {
                out.drain(..i);
            }
            // An empty assistant turn.
            3 => out.insert(i, assistant("")),
            // Text first in a result message.
            4 => {
                if let Some(mut list) = user_blocks(&m) {
                    list.reverse();
                    out[i] = user(blocks(list));
                }
            }
            // A result message split into two.
            5 => {
                if let Some(mut list) = user_blocks(&m).filter(|l| l.len() > 1) {
                    let rest = list.split_off(1);
                    out.splice(i..=i, [user(blocks(list)), user(blocks(rest))]);
                }
            }
            // One result lost from its message.
            6 => {
                if let Some(mut list) = user_blocks(&m).filter(|l| !l.is_empty()) {
                    list.remove(0);
                    out[i] = user(blocks(list));
                }
            }
            // An orphan result.
            _ => out.insert(i, user(blocks(vec![result(&format!("stray-{s}"))]))),
        }
        s += 1;
    }
    out
}

/// Every piece of content a provider should still see after the repair.
fn payloads(msgs: &[Message]) -> Vec<String> {
    msgs.iter()
        .flat_map(|m| match &content(m) {
            Value::String(s) if trimmed_len(s) > 0 => vec![s.to_string_lossy()],
            Value::String(_) => Vec::new(),
            other => array(other)
                .iter()
                .filter_map(|b| match field(b, "type").as_str() {
                    "text" => Some(field(b, "text")),
                    "tool_result" => Some(field(b, "content")),
                    _ => None,
                })
                .collect(),
        })
        .collect()
}

#[test]
fn holds_for_2000_seeded_random_sessions() {
    for seed in 1..=2_000 {
        let mut rand = Prng(seed);
        let built = build(&mut rand);
        let broken = mutate(&built, &mut rand);
        let out = normalize(&broken);
        let at = format!("seed {seed}: {}", said(&broken));
        assert_contract(&out, &at);
        // Idempotent: a second pass changes nothing.
        assert!(unchanged(&out), "{at}");
        let seen = said(&out);
        for p in payloads(&broken) {
            assert!(seen.contains(&p), "{p} lost, {at}");
        }
    }
}

#[test]
fn holds_for_2000_seeded_random_sessions_with_person_turns_anywhere() {
    for seed in 1..=2_000 {
        let mut rand = Prng(seed);
        let built = build(&mut rand);
        let mut broken = mutate(&built, &mut rand);
        let people: Vec<Message> = (0..1 + rand.below(3))
            .map(|k| task_turn(format!("person-{seed}-{k}").as_str()))
            .collect();
        for person in &people {
            let at = rand.below(broken.len() + 1);
            broken.insert(at, person.clone());
        }
        let out = normalize(&broken);
        let at = format!("seed {seed}: {}", said(&broken));
        assert_contract(&out, &at);
        assert!(unchanged(&out), "{at}");
        let seen = said(&out);
        for p in payloads(&broken) {
            assert!(seen.contains(&p), "{p} lost, {at}");
        }
        // Each person turn is its own turn, the same object, mark included.
        for person in &people {
            assert!(out.iter().any(|m| Rc::ptr_eq(m, person)), "{at}");
        }
    }
}

#[test]
fn the_session_holds_the_answer_and_then_the_persons_turn() {
    let call_a = messages(&parse(
        r#"[{"role":"assistant","content":"","tool_calls":[{"id":"call_a","name":"file_read","input":{}}]}]"#,
    ));
    let out = normalize(&[
        task_turn("old request"),
        assistant("done"),
        call_a[0].clone(),
        task_turn("new request"),
        user(blocks(vec![
            result_with("call_a", "ok"),
            text("[VERIFY] gate"),
        ])),
    ]);
    let tail: Vec<Value> = out.iter().rev().take(2).rev().map(content).collect();
    assert_eq!(
        tail,
        [
            blocks(vec![result_with("call_a", "ok"), text("[VERIFY] gate")]),
            Value::from("new request"),
        ]
    );
}
