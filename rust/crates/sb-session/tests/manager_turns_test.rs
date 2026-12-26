//! `orchestrator-session-manager.system-turn.test.ts` and `.task-turn.test.ts`. Where those
//! read an adapter's private `buildMessages`, these read the request the adapter sends to a
//! server on this machine.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::json::Value;
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::ollama::OllamaProvider;
use sb_providers::agents::providers::openai::{OpenAiProvider, ProviderDeps};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::sink::{Reply, Sink};
use sb_rt::Task;
use sb_session::agents::conversation_normalizer::{
    INTERRUPTED_TOOL_RESULT, normalize_conversation,
};
use sb_session::agents::message::{Message, content, member, role_is, to_contract};
use sb_session::agents::orchestrator_session_manager::{SessionManager, SessionRef};
use sb_session::agents::orchestrator_session_manager_task_turn::{
    fresh_run_session, is_system_turn, is_task_turn, push_system_turn, task_turn,
};
use sb_session::agents::session_compaction::{CompactionOptions, compact_session};
use support::{deps, manager, message, parse};

const SAID: &str = "move the export button to the settings tab";
const GATE: &str = "[LOOP RECOVERY] Stop restating the plan; open the file and change it.";

const TASK: &str = "List every ferry that leaves the north pier after six and its fare";
const OLD: &str = "What was the bakery's opening time last spring?";
const CHECK: &str = "[VERIFIER] You said it is done, but nothing was checked. Check it.";
const OLD_REQUEST: &str = "Draft the bakery's winter opening hours";

fn world<F: Future<Output = ()> + 'static>(test: F) {
    support::logger("error");
    sb_rt::run(test).expect("a runtime");
}

fn m(text: &str) -> Message {
    message(&parse(text))
}

fn chat(sm: &SessionManager, id: &str) -> SessionRef {
    sm.get_or_create_session(id).unwrap()
}

fn history(session: &SessionRef) -> Vec<Message> {
    session.borrow().messages.clone()
}

fn visible(session: &SessionRef) -> Vec<Message> {
    session
        .borrow()
        .visible_messages
        .clone()
        .unwrap_or_default()
}

fn push(session: &SessionRef, message: Message) {
    session.borrow_mut().messages.push(message);
}

fn user_says(sm: &SessionManager, session: &SessionRef, content: impl Into<Value>) {
    sm.append_visible_user_message(session, content);
}

fn answers(sm: &SessionManager, session: &SessionRef, text: &str) {
    sm.append_visible_assistant_message(session, &JsString::from(text));
}

fn said(sm: &SessionManager, session: &SessionRef) -> String {
    sm.extract_last_user_message(session)
        .unwrap()
        .to_string_lossy()
}

fn text_member(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn blocks(message: &Message) -> Vec<Value> {
    content(message)
        .as_array()
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn text_of(message: &Message) -> String {
    match content(message) {
        Value::String(text) => text.to_string_lossy(),
        _ => blocks(message)
            .iter()
            .filter(|b| text_member(b, "type") == "text")
            .map(|b| text_member(b, "text"))
            .collect(),
    }
}

fn texts(messages: &[Message]) -> Vec<String> {
    messages.iter().map(text_of).collect()
}

fn call_ids(message: &Message) -> Vec<String> {
    member(message, "tool_calls")
        .as_array()
        .map(|calls| calls.iter().map(|c| text_member(c, "id")).collect())
        .unwrap_or_default()
}

fn tasks(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| is_task_turn(m))
        .map(text_of)
        .collect()
}

fn restored(session: &SessionRef) -> SessionRef {
    let text = SessionManager::serialize_session(&session.borrow()).unwrap();
    Rc::new(RefCell::new(
        SessionManager::deserialize_session(&text).expect("restored"),
    ))
}

fn compacted(messages: &[Message], max_tokens: f64) -> Vec<Message> {
    let result = compact_session(
        messages,
        &CompactionOptions {
            max_tokens,
            preserve_recent: Some(4),
            ..CompactionOptions::default()
        },
    )
    .unwrap();
    assert!(result.compacted);
    result.messages
}

/// What a provider is given, as text.
/// Node's `fetch`.
struct Net;

impl Fetch for Net {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        Client::global().fetch(url, init)
    }
}

/// No adapter here runs a program.
struct NoSpawn;

impl SpawnSync for NoSpawn {
    fn spawn_sync(
        &self,
        command: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        Err(AppError::new(format!("no program is run: {command}")))
    }
}

/// The request bodies of the Claude, OpenAI and Ollama adapters for `messages`.
async fn wire(messages: &[Message]) -> Vec<String> {
    let typed: Vec<ConversationMessage> = messages.iter().map(|m| to_contract(m)).collect();
    let mut bodies = Vec::new();
    for (adapter, reply) in [
        (
            "claude",
            r#"{"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        ),
        (
            "openai",
            r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
        ),
        (
            "ollama",
            r#"{"message":{"role":"assistant","content":"ok"},"done":true}"#,
        ),
    ] {
        let sink = Sink::start(Box::new(move |_| {
            let mut reply = Reply::json(200, reply);
            reply
                .headers
                .push(("connection".to_owned(), "close".to_owned()));
            Some(reply)
        }))
        .unwrap();
        let http: Http = Rc::new(Net);
        let key = ["test-", "key"].concat();
        let provider: Box<dyn IAIProvider> = match adapter {
            "claude" => {
                let env = [("ANTHROPIC_BASE_URL".to_owned(), sink.origin())]
                    .into_iter()
                    .collect();
                Box::new(ClaudeProvider::new(
                    ClaudeAuth::ApiKey(key),
                    None,
                    http,
                    &env,
                ))
            }
            "openai" => {
                let deps = ProviderDeps {
                    http,
                    env: Default::default(),
                    spawn_sync: Rc::new(NoSpawn),
                };
                Box::new(
                    OpenAiProvider::new(key.as_str(), "gpt-5.2", &sink.origin(), "OpenAI", deps)
                        .unwrap(),
                )
            }
            _ => Box::new(OllamaProvider::new("llama3.3", &sink.origin(), http)),
        };
        provider
            .chat(&JsString::from("sys"), typed.clone(), Vec::new(), None)
            .await
            .unwrap();
        bodies.push(String::from_utf8(sink.take().remove(0).body).unwrap());
    }
    bodies
}

fn session_with_gate(sm: &SessionManager) -> SessionRef {
    let session = chat(sm, "chat-1");
    user_says(sm, &session, SAID);
    push(
        &session,
        m(r#"{"role":"assistant","content":"Here is my plan again: …"}"#),
    );
    push_system_turn(&mut session.borrow_mut().messages, GATE);
    session
}

// a system turn is not what the user last said

#[test]
fn both_reads_return_the_persons_words_past_the_gate() {
    world(async {
        let sm = manager(deps());
        let session = session_with_gate(&sm);
        let last = history(&session).pop().unwrap();
        assert!(role_is(&last, "user"));
        assert_eq!(content(&last), &Value::from(GATE));
        assert_eq!(said(&sm, &session), SAID);
        assert_eq!(
            sm.extract_last_user_content(&session).unwrap(),
            Some(Value::from(SAID))
        );
    });
}

#[test]
fn a_session_holding_only_system_turns_reads_empty() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-2");
        push_system_turn(&mut session.borrow_mut().messages, GATE);
        assert_eq!(said(&sm, &session), "");
    });
}

#[test]
fn the_system_mark_survives_a_restart() {
    world(async {
        let sm = manager(deps());
        let session = restored(&session_with_gate(&sm));
        assert!(is_system_turn(&history(&session).pop().unwrap()));
        assert_eq!(said(&manager(deps()), &session), SAID);
    });
}

#[test]
fn the_system_mark_survives_compaction() {
    world(async {
        let sm = manager(deps());
        let session = session_with_gate(&sm);
        let mut messages = Vec::new();
        for i in 0..30 {
            messages.push(m(&format!(
                r#"{{"role":"user","content":"older question {i} {}"}}"#,
                "x".repeat(400)
            )));
            messages.push(m(&format!(
                r#"{{"role":"assistant","content":"older answer {i} {}"}}"#,
                "y".repeat(400)
            )));
        }
        messages.extend(history(&session));
        for max_tokens in [600.0, 40.0] {
            let result = compacted(&messages, max_tokens);
            let gate = result.last().unwrap();
            assert!(is_system_turn(gate));
            let persons: Vec<&Message> = result.iter().filter(|m| is_task_turn(m)).collect();
            assert_eq!(persons.len(), 1);
            if max_tokens == 600.0 {
                assert!(text_of(gate).starts_with(&GATE.chars().take(10).collect::<String>()));
                assert_eq!(content(persons[0]), &Value::from(SAID));
            } else {
                assert!(text_of(gate).contains("truncated to fit the context window"));
                assert!(text_of(persons[0]).contains("truncated to fit the context window"));
            }
        }
    });
}

#[test]
fn a_gate_after_an_unanswered_call_is_not_folded_into_the_answer() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-3");
        user_says(&sm, &session, SAID);
        push(
            &session,
            m(
                r#"{"role":"assistant","content":"","tool_calls":[{"id":"call-1","name":"file_read","input":{}}]}"#,
            ),
        );
        push_system_turn(&mut session.borrow_mut().messages, GATE);

        let normalized = normalize_conversation(&history(&session)).unwrap().unwrap();
        session.borrow_mut().messages = normalized;

        let messages = history(&session);
        let answer = &messages[messages.len() - 2];
        assert!(role_is(answer, "user"));
        let results = blocks(answer);
        assert_eq!(results.len(), 1);
        assert_eq!(text_member(&results[0], "type"), "tool_result");
        assert_eq!(text_member(&results[0], "tool_use_id"), "call-1");
        assert_eq!(text_member(&results[0], "content"), INTERRUPTED_TOOL_RESULT);
        assert!(is_system_turn(messages.last().unwrap()));
        assert_eq!(said(&sm, &session), SAID);
    });
}

#[test]
fn the_system_mark_never_reaches_a_provider() {
    world(async {
        let sm = manager(deps());
        for sent in wire(&history(&session_with_gate(&sm))).await {
            assert!(sent.contains(GATE), "{sent}");
            assert!(!sent.contains("systemTurn"), "{sent}");
        }
    });
}

// the trim keeps the run's task turn

fn image_task() -> Value {
    parse(&format!(
        r#"[{{"type":"text","text":"{TASK}"}},{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}}}}]"#
    ))
}

/// The call ids of one test.
#[derive(Default)]
struct Calls(Cell<usize>);

impl Calls {
    fn pair(&self) -> Vec<Message> {
        let n = self.0.replace(self.0.get() + 1);
        let id = format!("call-{n}");
        vec![
            m(&format!(
                r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"{id}","name":"timetable_read","input":{{}}}}]}}"#
            )),
            m(&format!(
                r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"{id}","content":"ok"}}]}}"#
            )),
        ]
    }

    fn pairs(&self, n: usize) -> Vec<Vec<Message>> {
        (0..n).map(|_| self.pair()).collect()
    }
}

fn add(session: &SessionRef, steps: Vec<Vec<Message>>) {
    session
        .borrow_mut()
        .messages
        .extend(steps.into_iter().flatten());
}

fn plain(role: &str, text: &str) -> Message {
    sb_session::agents::message::message(role, Value::from(text))
}

fn assert_sendable(messages: &[Message], max: usize) {
    assert!(messages.len() <= max);
    let head = &messages[0];
    assert!(role_is(head, "user"), "the head is a user turn");
    let is_result = |b: &Value| text_member(b, "type") == "tool_result";
    assert!(
        !blocks(head).iter().any(is_result),
        "the head is no tool_result"
    );
    for (i, message) in messages.iter().enumerate() {
        for block in blocks(message).iter().filter(|b| is_result(b)) {
            assert!(
                call_ids(&messages[i - 1]).contains(&text_member(block, "tool_use_id")),
                "tool_result at {i} follows its tool_use"
            );
        }
    }
}

fn run_steps(
    sm: &SessionManager,
    session: &SessionRef,
    steps: Vec<Vec<Message>>,
    max: usize,
) -> usize {
    let mut trims = 0;
    for step in steps {
        session.borrow_mut().messages.extend(step);
        if !sm.trim_session(session, max).unwrap().is_empty() {
            trims += 1;
        }
        let messages = history(session);
        assert!(texts(&messages).iter().any(|t| t == TASK), "the task stays");
        if trims > 0 {
            assert_eq!(text_of(&messages[0]), TASK, "once trimmed the task leads");
        }
        assert_sendable(&messages, max * 2);
    }
    trims
}

#[test]
fn soft_trim_a_gate_after_the_task_does_not_become_the_head() {
    world(async {
        let sm = manager(deps());
        let calls = Calls::default();
        let session = chat(&sm, "soft");
        user_says(&sm, &session, TASK);
        let mut steps = calls.pairs(15);
        steps.push(vec![plain("assistant", "All fares are listed.")]);
        steps.push(vec![plain("user", CHECK)]);
        steps.extend(calls.pairs(15));
        let trims = run_steps(&sm, &session, steps, 40);

        assert!(trims > 0, "the soft trim ran");
        let messages = history(&session);
        assert!(messages.len() <= 40);
        assert!(texts(&messages).iter().any(|t| t == CHECK));
        assert!(texts(&visible(&session)).iter().any(|t| t == TASK));
        assert_sendable(&messages, 40);
    });
}

#[test]
fn hard_cap_the_head_is_the_image_task() {
    world(async {
        let sm = manager(deps());
        let calls = Calls::default();
        let session = chat(&sm, "hard");
        user_says(&sm, &session, OLD);
        answers(&sm, &session, "It opened at seven.");
        user_says(&sm, &session, image_task());
        let trims = run_steps(&sm, &session, calls.pairs(60), 40);

        assert!(trims > 0, "the hard-cap trim ran");
        let messages = history(&session);
        assert_eq!(content(&messages[0]), &image_task());
        assert!(!texts(&messages).iter().any(|t| t == OLD));
        assert!(!texts(&visible(&session)).iter().any(|t| t == OLD));
        assert_sendable(&messages, 80);
        assert_eq!(
            call_ids(&messages[messages.len() - 2]).first(),
            Some(&format!("call-{}", calls.0.get() - 1))
        );
    });
}

#[test]
fn a_limit_that_drops_keeps_the_current_task_in_one_trim() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "shrink");
        user_says(&sm, &session, OLD);
        answers(&sm, &session, "It opened at seven.");
        user_says(&sm, &session, TASK);
        add(&session, Calls::default().pairs(50));
        assert!(sm.trim_session(&session, 80).unwrap().is_empty());

        let removed = sm.trim_session(&session, 40).unwrap();

        assert!(texts(&removed).iter().any(|t| t == OLD));
        assert_eq!(text_of(&history(&session)[0]), TASK);
        assert_sendable(&history(&session), 40);
    });
}

/// Ten old chat turns, the image task, tool pairs, a gate and more pairs: 38 turns.
fn inside_window(sm: &SessionManager, name: &str) -> SessionRef {
    let calls = Calls::default();
    let session = chat(sm, name);
    for i in 0..10 {
        user_says(sm, &session, format!("{OLD} ({i})").as_str());
        answers(sm, &session, "It opened at seven.");
    }
    user_says(sm, &session, image_task());
    add(&session, calls.pairs(4));
    push(&session, plain("user", CHECK));
    add(&session, calls.pairs(4));
    session
}

#[test]
fn the_task_inside_the_window_is_the_latest_cut() {
    world(async {
        let sm = manager(deps());
        let session = inside_window(&sm, "inside");
        sm.trim_session(&session, 19).unwrap();
        assert_eq!(content(&history(&session)[0]), &image_task());
        assert_sendable(&history(&session), 19);
    });
}

#[test]
fn the_task_inside_the_window_only_the_overflow_goes() {
    world(async {
        let sm = manager(deps());
        let session = inside_window(&sm, "inside-keeps");
        let removed = sm.trim_session(&session, 20).unwrap();
        assert_eq!(removed.len(), 18);
        let messages = history(&session);
        assert_eq!(text_of(&messages[0]), format!("{OLD} (9)"));
        assert_eq!(content(&messages[2]), &image_task());
        assert_sendable(&messages, 20);
    });
}

#[test]
fn keeping_the_task_in_front_costs_one_slot() {
    world(async {
        let sm = manager(deps());
        let calls = Calls::default();
        let session = chat(&sm, "one-slot");
        user_says(&sm, &session, TASK);
        add(&session, calls.pairs(10));
        push(&session, plain("assistant", "All fares are listed."));
        push(&session, plain("user", CHECK));
        add(&session, calls.pairs(10));

        sm.trim_session(&session, 21).unwrap();

        assert_eq!(text_of(&history(&session)[0]), TASK);
        assert_sendable(&history(&session), 21);
    });
}

#[test]
fn a_history_with_no_task_turn_trims_at_the_first_safe_boundary() {
    world(async {
        let sm = manager(deps());
        let calls = Calls::default();
        let session = chat(&sm, "unmarked");
        push(&session, plain("user", TASK));
        add(&session, calls.pairs(15));
        push(&session, plain("user", CHECK));
        add(&session, calls.pairs(15));

        sm.trim_session(&session, 40).unwrap();

        assert_eq!(text_of(&history(&session)[0]), CHECK);
    });
}

// the task-turn mark

#[test]
fn the_task_mark_is_set_on_a_persons_turn_and_a_run_request() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "mark");
        user_says(&sm, &session, TASK);
        assert!(is_task_turn(&history(&session)[0]));

        let fresh = fresh_run_session(TASK);
        assert!(role_is(&fresh.messages[0], "user"));
        assert_eq!(content(&fresh.messages[0]), &Value::from(TASK));
        assert!(is_task_turn(&fresh.messages[0]));
    });
}

#[test]
fn the_task_mark_survives_a_restart() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "restart");
        user_says(&sm, &session, OLD);
        answers(&sm, &session, "It opened at seven.");
        user_says(&sm, &session, image_task());
        add(&session, Calls::default().pairs(3));
        assert_eq!(tasks(&history(&restored(&session))), [OLD, TASK]);
    });
}

#[test]
fn the_task_mark_survives_compaction() {
    world(async {
        let mut messages = Vec::new();
        for i in 0..30 {
            messages.push(task_turn(format!("{OLD} {i} {}", "x".repeat(400)).as_str()));
            messages.push(plain(
                "assistant",
                &format!("answer {i} {}", "y".repeat(400)),
            ));
        }
        messages.push(task_turn(TASK));
        messages.push(plain("assistant", "Reading the timetable."));
        for max_tokens in [600.0, 40.0] {
            let result = compacted(&messages, max_tokens);
            let newest = result.iter().rfind(|m| role_is(m, "user")).unwrap();
            assert!(is_task_turn(newest), "still marked at {max_tokens} tokens");
            if max_tokens == 600.0 {
                assert!(text_of(newest).starts_with(&TASK.chars().take(20).collect::<String>()));
            }
        }
    });
}

#[test]
fn the_task_mark_never_reaches_a_provider() {
    world(async {
        let messages = [
            task_turn(TASK),
            plain("assistant", "On it."),
            task_turn(image_task()),
        ];
        for sent in wire(&messages).await {
            assert!(sent.contains(TASK), "{sent}");
            assert!(!sent.contains("taskTurn"), "{sent}");
        }
    });
}

// a request after an interrupted call

fn interrupted_session(sm: &SessionManager, name: &str) -> SessionRef {
    let session = chat(sm, name);
    user_says(sm, &session, OLD_REQUEST);
    push(
        &session,
        m(
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"cut-1","name":"timetable_read","input":{}}]}"#,
        ),
    );
    user_says(sm, &session, TASK);
    session
}

#[test]
fn normalizing_keeps_the_request_as_its_own_marked_turn() {
    world(async {
        let sm = manager(deps());
        let session = interrupted_session(&sm, "normalize");
        let messages = history(&session);
        let request = messages.last().unwrap().clone();

        let normalized = normalize_conversation(&messages).unwrap().unwrap();

        assert_eq!(normalized.len(), 4);
        assert_eq!(
            content(&normalized[2]),
            &parse(&format!(
                r#"[{{"type":"tool_result","tool_use_id":"cut-1","content":"{INTERRUPTED_TOOL_RESULT}","is_error":true}}]"#
            ))
        );
        assert!(Rc::ptr_eq(&normalized[3], &request), "the same turn");
        assert!(is_task_turn(&normalized[3]));
        // `None`: the history is already normal, and stays the one it is.
        assert!(normalize_conversation(&normalized).unwrap().is_none());
    });
}

#[test]
fn the_mark_survives_a_restart_of_the_interrupted_session() {
    world(async {
        let sm = manager(deps());
        let session = restored(&interrupted_session(&sm, "restart-cut"));
        let messages = history(&session);
        assert_eq!(tasks(&messages), [OLD_REQUEST, TASK]);
        assert_eq!(text_of(messages.last().unwrap()), TASK);
    });
}

#[test]
fn normalized_and_trimmed_over_60_pairs_the_current_request_leads() {
    world(async {
        let sm = manager(deps());
        let session = interrupted_session(&sm, "cut-run");
        let mut trims = 0;
        for step in Calls::default().pairs(60) {
            if let Some(normalized) = normalize_conversation(&history(&session)).unwrap() {
                session.borrow_mut().messages = normalized;
            }
            session.borrow_mut().messages.extend(step);
            if !sm.trim_session(&session, 40).unwrap().is_empty() {
                trims += 1;
            }
            let messages = history(&session);
            assert!(texts(&messages).iter().any(|t| t == TASK));
            if trims > 0 {
                assert_eq!(text_of(&messages[0]), TASK);
                assert!(!texts(&messages).iter().any(|t| t == OLD_REQUEST));
            }
            assert_sendable(&messages, 80);
        }
        assert!(trims > 0, "the trim ran");
    });
}

#[test]
fn an_orphaned_result_rewritten_as_text_keeps_the_mark() {
    let turn = task_turn(parse(&format!(
        r#"[{{"type":"tool_result","tool_use_id":"gone-1","content":"ok"}},{{"type":"text","text":"{TASK}"}}]"#
    )));
    let kept = normalize_conversation(std::slice::from_ref(&turn))
        .unwrap()
        .unwrap();
    assert!(!Rc::ptr_eq(&kept[0], &turn));
    assert!(is_task_turn(&kept[0]));
}
