//! `silentStream` on its own: `orchestrator-streaming-flag.test.ts`,
//! `orchestrator-turn-context.test.ts`, `orchestrator-hard-timeout-retry-prompt.test.ts` and the
//! ORC-21 case of `provider-failure-notice.test.ts`.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::policy::{RunBudgetPolicy, RunMode};
use sb_kernel::agent_core::control::run_clock::{RunClock, open_run_clock};
use sb_kernel::agent_core::model::model_gateway::SilentStreamArgs;
use sb_replay::TempDir;
use sb_rt::agent_core::control::clock::FakeClock;
use sb_rt::{AbortController, AbortReason};
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_session::agents::recall_ledger::RecallLedger;

const ANSWER: &str = "Here is the answer.";

struct Built {
    orch: Rc<Orchestrator>,
    channel: Rc<Chan>,
    _project: TempDir,
}

fn build(model: &Rc<Model>, change: impl FnOnce(&mut OrchestratorOptions)) -> Built {
    let channel: Rc<Chan> = Rc::default();
    let project = TempDir::new().unwrap();
    let mut opts = options(model, Vec::new(), &channel, &project.path());
    change(&mut opts);
    Built {
        orch: Orchestrator::new(opts).unwrap(),
        channel,
        _project: project,
    }
}

fn message(value: &str) -> Object {
    sb_js::json::parse(value)
        .unwrap()
        .as_object()
        .unwrap()
        .clone()
}

fn session(messages: Vec<Object>) -> SessionRef {
    Rc::new(RefCell::new(Session {
        messages: messages.into_iter().map(Rc::new).collect(),
        visible_messages: Some(Vec::new()),
        last_activity: 0.0,
        conversation_scope: None,
        profile_key: None,
        mixed_participants: None,
        memory_owner_id: None,
        post_setup_bootstrap_delivered: None,
        last_journal_snapshot: None,
        reflection_override_count: None,
        compaction_summary: None,
        last_input_tokens: None,
        consumed_write_rejections: None,
    }))
}

fn hi() -> SessionRef {
    session(vec![message(r#"{"role":"user","content":"hi"}"#)])
}

fn args(chat: &str, system: &str, session: &SessionRef, model: &Rc<Model>) -> SilentStreamArgs {
    SilentStreamArgs {
        chat_id: chat.to_owned(),
        system_prompt: js(system),
        session: session.clone(),
        provider: model.clone() as Rc<dyn IAIProvider>,
        tool_definitions: Vec::new(),
        external_signal: None,
        on_liveness: None,
        run_clock: None,
        turn_context: None,
    }
}

fn under(clock: &Rc<dyn RunClock>) -> Option<Rc<dyn Any>> {
    Some(Rc::new(clock.clone()) as Rc<dyn Any>)
}

fn policy(inactivity_ms: f64, stall_ms: f64, output: f64, cost: f64) -> RunBudgetPolicy {
    RunBudgetPolicy {
        mode: RunMode::Background,
        task_hard_ms: f64::INFINITY,
        task_inactivity_ms: inactivity_ms,
        call_first_response_ms: 600_000.0,
        call_stall_ms: stall_ms,
        call_hard_ms: 600_000.0,
        output_token_cap: output,
        cost_cap_usd: cost,
    }
}

fn silence_policy() -> RunBudgetPolicy {
    policy(1_800_000.0, 300_000.0, f64::INFINITY, f64::INFINITY)
}

fn run_clock(clock: &FakeClock, policy: &RunBudgetPolicy) -> Rc<dyn RunClock> {
    open_run_clock(Rc::new(clock.clone()), policy)
}

async fn stream(built: &Built, args: SilentStreamArgs) -> Result<ProviderResponse, AppError> {
    built.orch.clone().silent_stream_for_tests(args).await
}

/// A provider that can do both.
fn both(name: &str) -> Rc<Model> {
    Model::named(
        name,
        true,
        always(text_reply(ANSWER)),
        always(text_reply(ANSWER)),
    )
}

/// The turn's "Provider call" line for one chat.
fn call_line(chat: &str) -> Object {
    logged("Provider call")
        .into_iter()
        .find(|line| {
            let is = |key: &str, value: &str| {
                line.get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|v| v.to_string_lossy() == value)
            };
            is("label", "turn") && is("chatId", chat)
        })
        .unwrap()
}

fn number(line: &Object, key: &str) -> Option<f64> {
    match line.get(key) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

// ---------------------------------------------------------------- STREAMING_ENABLED (N-3)

async fn turn(built: &Built, chat: &str) {
    say(&built.orch, chat, "u1", "What is the answer?").await;
}

fn renders(built: &Built, chat: &str) -> usize {
    built
        .channel
        .to(chat)
        .iter()
        .filter(|m| m.contains(ANSWER))
        .count()
}

#[test]
fn false_model_turns_call_chat_and_the_reply_is_sent_once() {
    run(async {
        let model = both("mock-flag-off");
        let built = build(&model, |o| {
            o.streaming_enabled = Some(false);
            o.agent_core_clock = Some(Rc::new(FakeClock::default()));
        });
        turn(&built, "stream-off").await;
        // The port's channels have no streaming-message methods, so no partial reply can be made.
        assert_eq!(model.streamed(), 0);
        assert!(model.chatted() > 0);
        assert_eq!(renders(&built, "stream-off"), 1);
    });
}

#[test]
fn default_and_true_model_turns_stream_as_before() {
    run(async {
        for (flag, chat) in [(None, "stream-default"), (Some(true), "stream-on")] {
            let model = both(&format!("mock-{chat}"));
            let built = build(&model, |o| {
                o.streaming_enabled = flag;
                o.agent_core_clock = Some(Rc::new(FakeClock::default()));
            });
            turn(&built, chat).await;
            assert!(model.streamed() > 0);
            assert_eq!(model.chatted(), 0);
            assert_eq!(renders(&built, chat), 1);
        }
    });
}

#[test]
fn false_a_cancelled_call_is_rethrown_as_a_cancel() {
    run(async {
        let controller = AbortController::new();
        let abort = controller.clone();
        let model = Model::named(
            "mock-cancelled",
            true,
            Box::new(move |_| {
                abort.abort(AbortReason::Aborted);
                Some(Err(AppError::new("The operation was aborted.")))
            }),
            always(text_reply(ANSWER)),
        );
        let health = health();
        let held = health.clone();
        let built = build(&model, |o| {
            o.streaming_enabled = Some(false);
            o.provider_health = held;
        });
        let clock = run_clock(&FakeClock::default(), &silence_policy());
        let mut call = args("cancelled", "system", &hi(), &model);
        call.external_signal = Some(controller.signal().clone());
        call.run_clock = under(&clock);
        let error = stream(&built, call).await.unwrap_err();
        assert!(error.message.contains("aborted"), "{}", error.message);
        assert!(health.get_entry("mock-cancelled").is_none());
    });
}

// ------------------------------------- an answered call without stream chunks is not silence

const CALL_MS: f64 = 60_000.0;

/// A provider whose calls take a minute of the fake clock and then answer.
fn slow(name: &str, clock: &FakeClock, reply: Result<ProviderResponse, &'static str>) -> Rc<Model> {
    let script = |clock: FakeClock, reply: Result<ProviderResponse, &'static str>| -> Script {
        Box::new(move |_| {
            clock.advance(CALL_MS);
            Some(reply.clone().map_err(AppError::new))
        })
    };
    Model::named(
        name,
        true,
        script(clock.clone(), reply.clone()),
        script(clock.clone(), reply),
    )
}

async fn timed_call(
    built: &Built,
    model: &Rc<Model>,
    clock: &Rc<dyn RunClock>,
) -> Result<ProviderResponse, AppError> {
    let mut call = args(&model.name, "system", &hi(), model);
    call.run_clock = under(clock);
    stream(built, call).await
}

fn setup(clock: &FakeClock, model: &Rc<Model>, streaming: bool) -> (Built, Rc<dyn RunClock>) {
    let held = clock.clone();
    let built = build(model, |o| {
        o.streaming_enabled = Some(streaming);
        o.agent_core_clock = Some(Rc::new(held));
    });
    (built, run_clock(clock, &silence_policy()))
}

#[test]
fn streaming_off_thirty_answered_calls_leave_the_run_under_its_silence_ceiling() {
    run(async {
        let clock = FakeClock::default();
        let model = slow("mock-silence-answered", &clock, Ok(text_reply(ANSWER)));
        let (built, run) = setup(&clock, &model, false);
        for _ in 0..30 {
            timed_call(&built, &model, &run).await.unwrap();
        }
        assert_eq!(model.chatted(), 30);
        assert_eq!(run.accumulated_silent_ms(), 0.0);
        assert!(!run.silence_ceiling_exceeded());
    });
}

#[test]
fn a_stream_served_without_chunks_counts_the_same_way() {
    run(async {
        let clock = FakeClock::default();
        // An empty text sends no chunk; the tool call makes the response an answer.
        let chunkless = calls_reply("", vec![call("c1", "file_read", object(&[]))]);
        let model = slow("mock-silence-chunkless", &clock, Ok(chunkless));
        let (built, run) = setup(&clock, &model, true);
        timed_call(&built, &model, &run).await.unwrap();
        assert_eq!(model.streamed(), 1);
        assert_eq!(run.accumulated_silent_ms(), 0.0);
    });
}

#[test]
fn a_call_that_brought_no_answer_still_books_its_whole_wait() {
    run(async {
        let clock = FakeClock::default();
        let model = slow("mock-silence-empty", &clock, Ok(text_reply("")));
        let (built, run) = setup(&clock, &model, false);
        timed_call(&built, &model, &run).await.unwrap();
        assert_eq!(run.accumulated_silent_ms(), CALL_MS);

        let clock = FakeClock::default();
        let model = slow("mock-silence-failed", &clock, Err("socket hang up"));
        let (built, run) = setup(&clock, &model, false);
        timed_call(&built, &model, &run).await.unwrap();
        assert_eq!(run.accumulated_silent_ms(), CALL_MS);
    });
}

// ----------------------------------------------------------------------------- turn context

const SYSTEM: &str = "The run's system prompt.";
const CONTEXT: &str = "[Turn context]\n\n## Current Plan\n1. write a\n\nCurrent iteration: 4";

fn history() -> Vec<Object> {
    [
        r#"{"role":"user","content":"Write a.txt"}"#,
        r#"{"role":"assistant","content":"","tool_calls":[{"id":"c1","name":"file_write","input":{"path":"a.txt"}}]}"#,
        r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"File written: a.txt"}]}"#,
    ]
    .iter()
    .map(|m| message(m))
    .collect()
}

fn as_text(message: &Object) -> String {
    sb_js::json::stringify(&Value::Object(message.clone())).unwrap()
}

fn as_texts(messages: &[Object]) -> Vec<String> {
    messages.iter().map(as_text).collect()
}

fn stored(session: &SessionRef) -> Vec<String> {
    session
        .borrow()
        .messages
        .iter()
        .map(|m| as_text(m))
        .collect()
}

fn sent_texts(asked: &Asked) -> Vec<String> {
    asked.messages.iter().map(json_of).collect()
}

fn expect_context_sent_not_stored(asked: &Asked, session: &SessionRef) {
    assert_eq!(asked.system, SYSTEM);
    let sent = sent_texts(asked);
    let expected = as_texts(&history());
    assert_eq!(sent[..2], expected[..2]);
    let last = message(&format!(
        r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"c1","content":"File written: a.txt"}},{{"type":"text","text":{}}}]}}"#,
        sb_js::json::stringify(&Value::from(CONTEXT)).unwrap()
    ));
    assert_eq!(sent.last(), Some(&as_text(&last)));
    assert_eq!(stored(session), expected);
}

struct Sent {
    model: Rc<Model>,
    session: SessionRef,
}

/// One call of the turn-context cases.
async fn context_call(
    name: &str,
    chat_id: &str,
    streaming: bool,
    stream_script: Script,
    with_clock: bool,
    context: Option<&str>,
) -> Sent {
    let model = Model::named(name, true, always(text_reply("ok")), stream_script);
    let clock = FakeClock::default();
    let held = clock.clone();
    let built = build(&model, |o| {
        o.streaming_enabled = Some(streaming);
        o.agent_core_clock = Some(Rc::new(held));
    });
    let session = session(history());
    let run = run_clock(&clock, &silence_policy());
    let mut call = args(chat_id, SYSTEM, &session, &model);
    call.run_clock = with_clock.then(|| under(&run)).flatten();
    call.turn_context = context.map(JsString::from);
    stream(&built, call).await.unwrap();
    Sent { model, session }
}

#[test]
fn the_run_clock_stream_sends_the_context_and_logs_its_size() {
    run(async {
        let ok = always(text_reply("ok"));
        let sent = context_call("tc-runclock", "tc-chat-1", true, ok, true, Some(CONTEXT)).await;
        let asked = sent.model.asked.borrow()[0].clone();
        assert!(asked.streamed);
        expect_context_sent_not_stored(&asked, &sent.session);
        let line = call_line("tc-chat-1");
        assert_eq!(
            number(&line, "promptChars"),
            Some(sb_js::len16(SYSTEM) as f64)
        );
        assert_eq!(number(&line, "messages"), Some(3.0));
        assert_eq!(
            number(&line, "turnContextChars"),
            Some(sb_js::len16(CONTEXT) as f64)
        );
    });
}

#[test]
fn streaming_off_sends_the_context_through_chat() {
    run(async {
        let ok = always(text_reply("ok"));
        let sent = context_call("tc-chat", "tc-chat-3", false, ok, true, Some(CONTEXT)).await;
        assert_eq!(sent.model.streamed(), 0);
        let asked = sent.model.asked.borrow()[0].clone();
        expect_context_sent_not_stored(&asked, &sent.session);
    });
}

#[test]
fn the_non_streaming_retry_after_a_stream_error_sends_the_context_again() {
    run(async {
        let hang_up = failing("socket hang up");
        let sent = context_call("tc-retry", "tc-chat-4", true, hang_up, true, Some(CONTEXT)).await;
        assert_eq!(sent.model.chatted(), 1);
        let asked = sent.model.asked.borrow().last().unwrap().clone();
        expect_context_sent_not_stored(&asked, &sent.session);
    });
}

#[test]
fn a_call_without_a_context_sends_the_history_as_it_is_stored() {
    run(async {
        let ok = always(text_reply("ok"));
        let sent = context_call("tc-none", "tc-chat-5", true, ok, true, None).await;
        let asked = sent.model.asked.borrow()[0].clone();
        assert_eq!(sent_texts(&asked), as_texts(&history()));
        assert_eq!(
            number(&call_line("tc-chat-5"), "turnContextChars"),
            Some(0.0)
        );
    });
}

// ----------------------------------------------------------------- hard-timeout retry prompt

const AGENT: &str = "You are the test agent.";
const HARD_TIMEOUT: &str = r#"Call aborted: {"kind":"hard-timeout","scope":"call"}"#;

fn hung() -> Rc<Model> {
    Model::named(
        "mock-hung",
        true,
        always(text_reply("done")),
        failing(HARD_TIMEOUT),
    )
}

/// A text-heavy conversation: halving it takes summarization, not tool-result trimming.
fn long_conversation() -> Vec<Object> {
    let mut messages = Vec::new();
    for i in 0..12 {
        let request = "describe the level layout in detail. ".repeat(110);
        let answer = "the board has rows of tiles and a spawner. ".repeat(100);
        messages.push(message(&format!(
            r#"{{"role":"user","content":"Request {i}: {request}"}}"#
        )));
        messages.push(message(&format!(
            r#"{{"role":"assistant","content":"Answer {i}: {answer}"}}"#
        )));
    }
    messages
}

async fn retried(session: &SessionRef) -> (Rc<Model>, Asked) {
    let model = hung();
    let built = build(&model, |_| {});
    let clock = run_clock(
        &FakeClock::default(),
        &policy(600_000.0, 600_000.0, 100_000.0, 10.0),
    );
    let mut call = args("chat-hung", AGENT, session, &model);
    call.run_clock = under(&clock);
    stream(&built, call).await.unwrap();
    assert_eq!(model.streamed(), 1);
    assert_eq!(model.chatted(), 1);
    let retry = model.asked.borrow().last().unwrap().clone();
    built.orch.dispose().await;
    (model, retry)
}

#[test]
fn run_clock_path_the_retrys_system_prompt_carries_the_summary() {
    run(async {
        let session = session(long_conversation());
        let (_, retry) = retried(&session).await;
        let summary = session.borrow().compaction_summary.clone();
        let summary = summary
            .expect("the retry compaction did not summarize")
            .to_string_lossy();
        assert!(!summary.is_empty());
        assert!(retry.system.starts_with(AGENT));
        assert!(retry.system.contains(&summary));
    });
}

#[test]
fn run_clock_path_what_a_refresh_recalled_into_a_dropped_turn_reaches_the_retry() {
    run(async {
        const RECALLED: &str = "RECALLED-NOTE-7: the spawner reads its rates from a sidecar file";
        let mut messages = long_conversation();
        let mut early: Vec<Message> = messages[..3].iter().cloned().map(Rc::new).collect();
        RecallLedger::default()
            .add(&mut early, &js(RECALLED))
            .unwrap();
        messages.splice(0..3, early.iter().map(|m| (**m).clone()));
        let recall_turn = as_text(&messages[2]);
        let session = session(messages);

        let (_, retry) = retried(&session).await;
        let sent = sent_texts(&retry);
        // The compaction dropped the turn that carried the recall ...
        assert!(!sent.contains(&recall_turn));
        // ... and the recall rode on to the retry, once.
        assert_eq!(sent.join(",").matches(RECALLED).count(), 1);
    });
}

// ----------------------------------------------------------------------- ORC-21 (notice)

#[test]
fn repeated_failures_leave_one_redacted_bounded_notice_on_the_session() {
    run(async {
        // Built at run time: no key-shaped literal stands in the source.
        let key = format!("{}{}", "sk-ant-api03-", "abcdefghijklmnopqrstuvwxyz0123");
        let leaky = format!(
            "401 Unauthorized: invalid x-api-key {key} for org acme-prod request_id=req_42 {}",
            "x".repeat(2_000)
        );
        let model = Model::named(
            "claude",
            false,
            Box::new(move |_| Some(Err(AppError::new(leaky.as_str())))),
            failing("no stream"),
        );
        let built = build(&model, |o| o.streaming_enabled = Some(false));
        let session = session(vec![message(
            r#"{"role":"user","content":"rename the player controller"}"#,
        )]);
        // The original calls the fallback itself; with streaming off `silentStream` is that call.
        let clock = run_clock(&FakeClock::default(), &silence_policy());
        for _ in 0..3 {
            let mut failed = args("chat-1", "system", &session, &model);
            failed.run_clock = under(&clock);
            stream(&built, failed).await.unwrap();
        }
        assert_eq!(model.chatted(), 3);

        let held = session.borrow();
        let notices: Vec<String> = held
            .messages
            .iter()
            .filter(|m| m.get("role").and_then(Value::as_str) == Some(&js("user")))
            .filter_map(|m| m.get("content").and_then(Value::as_str))
            .map(JsString::to_string_lossy)
            .filter(|c| c.starts_with("[System: The AI provider"))
            .collect();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("claude"));
        assert!(!notices[0].contains(&key));
        assert!(notices[0].encode_utf16().count() < 700);
    });
}
