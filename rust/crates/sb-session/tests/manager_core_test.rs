//! `src/agents/orchestrator-session-manager.test.ts`, but for the once-per-process notice.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::goals::types::{GoalNodes, GoalTree};
use sb_contracts::learning::feedback::response_attribution::{ResponseAttribution, WarnedRule};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_rt::{Task, date_now};
use sb_session::agents::conversation_normalizer::{
    INTERRUPTED_TOOL_RESULT, normalize_conversation,
};
use sb_session::agents::message::{Message, content, member, role_is};
use sb_session::agents::orchestrator_session_manager::{
    FinalResponse, Session, SessionManager, SessionManagerDeps, SessionRef,
};
use sb_session::agents::orchestrator_session_manager_task_turn::last_task_turn_index;
use sb_session::agents::recall_ledger::RecallLedger;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use support::{Channel, MemoryStub, Policy, deps, listed, manager, message, messages, parse};

fn world<F: Future<Output = ()> + 'static>(test: F) {
    support::logger("error");
    sb_rt::run(test).expect("a runtime");
}

fn js(text: &str) -> JsString {
    JsString::from(text)
}

fn m(text: &str) -> Message {
    message(&parse(text))
}

fn push(session: &SessionRef, text: &str) {
    session.borrow_mut().messages.push(m(text));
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

fn value_of(message: &Message) -> Value {
    Value::Object((**message).clone())
}

fn stringified(messages: &[Message]) -> String {
    json::stringify(&listed(messages)).unwrap()
}

fn said(sm: &SessionManager, session: &SessionRef) -> JsString {
    sm.extract_last_user_message(session).unwrap()
}

fn said_content(sm: &SessionManager, session: &SessionRef) -> Option<Value> {
    sm.extract_last_user_content(session).unwrap()
}

fn chat(sm: &SessionManager, id: &str) -> SessionRef {
    sm.get_or_create_session(id).unwrap()
}

fn user_says(sm: &SessionManager, session: &SessionRef, text: &str) {
    sm.append_visible_user_message(session, Value::from(text));
}

fn answers(sm: &SessionManager, session: &SessionRef, text: &str) {
    sm.append_visible_assistant_message(session, &js(text));
}

fn holds(list: &[Message], message: &Message) -> bool {
    list.iter().any(|m| Rc::ptr_eq(m, message))
}

fn same_list(a: &[Message], b: &[Message]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Rc::ptr_eq(a, b))
}

fn normalized(session: &SessionRef) {
    let out = normalize_conversation(&history(session)).unwrap();
    if let Some(out) = out {
        session.borrow_mut().messages = out;
    }
}

fn from_end(session: &SessionRef, back: usize) -> Message {
    let messages = history(session);
    messages[messages.len() - back].clone()
}

/// What the channel was asked to send, with the options of a markdown send.
#[derive(Default)]
struct Recording {
    markdown: RefCell<Vec<(String, JsString, Option<SendMarkdownOptions>)>>,
    pills: RefCell<Vec<(String, JsString)>>,
    has_pill: bool,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Recording {
    async fn send_text(&self, _chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.markdown
            .borrow_mut()
            .push((chat_id.to_owned(), markdown.clone(), options));
        Ok(())
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        if !self.has_pill {
            return None;
        }
        self.pills
            .borrow_mut()
            .push((chat_id.to_owned(), text.clone()));
        Some(Box::pin(async { Ok(()) }))
    }
}

fn recording(has_pill: bool) -> (Rc<Recording>, Rc<SessionManager>) {
    let channel = Rc::new(Recording {
        has_pill,
        ..Recording::default()
    });
    let mut d = deps();
    d.channel = channel.clone();
    (channel, manager(d))
}

fn disk_deps(dir: &str) -> SessionManagerDeps {
    SessionManagerDeps {
        sessions_dir: Some(dir.to_owned()),
        memory_manager: Some(Rc::new(MemoryStub::default())),
        ..deps()
    }
}

fn goal_tree() -> GoalTree {
    GoalTree {
        root_id: "root".to_owned(),
        session_id: "scope-running".to_owned(),
        task_description: js("task"),
        nodes: GoalNodes::new(),
        created_at: 0.0,
        plan_summary: None,
    }
}

#[test]
fn creates_a_new_session_for_an_unknown_chat() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-new");
        assert!(session.borrow().messages.is_empty());
        assert_eq!(session.borrow().visible_messages, Some(Vec::new()));
        assert!(sm.sessions.borrow().contains_key("chat-new"));
    });
}

#[test]
fn returns_the_existing_session_and_refreshes_lru_order() {
    world(async {
        let sm = manager(deps());
        let first = chat(&sm, "chat-1");
        chat(&sm, "chat-2");
        assert!(Rc::ptr_eq(&first, &chat(&sm, "chat-1")));
        let keys: Vec<String> = sm.sessions.borrow().keys().cloned().collect();
        assert_eq!(keys, ["chat-2", "chat-1"]);
    });
}

#[test]
fn an_undisposed_manager_can_be_collected() {
    world(async {
        let held = manager(deps());
        let weak = Rc::downgrade(&held);
        drop(held);
        for _ in 0..20 {
            sb_rt::set_immediate().await;
        }
        assert!(weak.upgrade().is_none());
    });
}

/// Whether the runtime goes idle before an hour of virtual time passes.
async fn goes_idle() -> bool {
    let watchdog: Task<bool> = Task::pending();
    let ring = watchdog.clone();
    let timer = sb_rt::set_timeout(24.0 * 3_600_000.0, move || ring.settle(false));
    timer.unref();
    let idle = sb_rt::start(async {
        sb_rt::idle().await;
        true
    });
    let won = sb_rt::race(vec![idle, watchdog]).await.value;
    timer.clear();
    won
}

#[test]
fn the_cleanup_timer_never_keeps_the_process_alive() {
    world(async {
        sb_rt::use_virtual_time();
        // The probe tells a timer that keeps the process alive from one that does not.
        let kept = sb_rt::set_interval(3_600_000.0, || {});
        assert!(!goes_idle().await);
        kept.clear();
        let sm = manager(deps());
        assert!(goes_idle().await);
        sm.dispose().await;
    });
}

#[test]
fn lru_eviction_never_evicts_a_locked_chat() {
    world(async {
        let d = deps();
        let trees = d.active_goal_trees.clone();
        let sm = manager(d);
        let running = chat(&sm, "chat-running");
        running.borrow_mut().conversation_scope = Some(Value::from("scope-running"));
        let lock: Task<()> = Task::pending();
        sm.session_locks
            .borrow_mut()
            .insert("chat-running".to_owned(), lock.clone());
        trees
            .borrow_mut()
            .insert("scope-running".to_owned(), goal_tree());

        for i in 0..150 {
            chat(&sm, &format!("chat-{i}"));
        }

        assert!(Rc::ptr_eq(
            sm.sessions.borrow().get("chat-running").unwrap(),
            &running
        ));
        let held = sm.session_locks.borrow().get("chat-running").cloned();
        lock.settle(());
        assert!(held.expect("the lock stays").is_settled());
        assert!(trees.borrow().contains_key("scope-running"));
        assert_eq!(sm.sessions.borrow().len(), 100);
    });
}

#[test]
fn a_restored_session_takes_a_slot_under_the_cap() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let stored = Session {
            messages: vec![m(r#"{"role":"user","content":"hi"}"#)],
            visible_messages: Some(Vec::new()),
            last_activity: date_now(),
            ..Session::default()
        };
        std::fs::write(
            format!("{}/restored-chat.json", dir.path()),
            SessionManager::serialize_session(&stored).unwrap(),
        )
        .unwrap();
        let sm = manager(disk_deps(&dir.path()));
        for i in 0..100 {
            chat(&sm, &format!("chat-{i}"));
        }
        assert_eq!(history(&chat(&sm, "restored-chat")).len(), 1);
        assert_eq!(sm.sessions.borrow().len(), 100);
        sm.dispose().await;
    });
}

#[test]
fn append_visible_assistant_message_adds_to_both() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        answers(&sm, &session, "Hello there");
        let messages = history(&session);
        assert_eq!(messages.len(), 1);
        assert_eq!(
            value_of(&messages[0]),
            parse(r#"{"role":"assistant","content":"Hello there"}"#)
        );
        assert_eq!(visible(&session).len(), 1);
        assert!(Rc::ptr_eq(&visible(&session)[0], &messages[0]));
    });
}

#[test]
fn get_visible_transcript_returns_visible_messages() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        user_says(&sm, &session, "Hi");
        answers(&sm, &session, "Hello!");
        let transcript = sm.get_visible_transcript(&session);
        assert_eq!(transcript.len(), 2);
        assert!(role_is(&transcript[0], "user"));
        assert!(role_is(&transcript[1], "assistant"));
    });
}

#[test]
fn send_markdown_appends_and_calls_the_channel() {
    world(async {
        let (channel, sm) = recording(false);
        let session = chat(&sm, "chat-1");
        sm.send_visible_assistant_markdown("chat-1", &session, &js("**bold**"), None)
            .await
            .unwrap();
        assert_eq!(history(&session).len(), 1);
        assert_eq!(
            value_of(&history(&session)[0]),
            parse(r#"{"role":"assistant","content":"**bold**"}"#)
        );
        assert_eq!(
            *channel.markdown.borrow(),
            vec![("chat-1".to_owned(), js("**bold**"), None)]
        );
    });
}

#[test]
fn a_final_response_sends_footer_and_attribution_and_records_the_answer_alone() {
    world(async {
        let (channel, sm) = recording(false);
        let session = chat(&sm, "chat-1");
        let attribution = ResponseAttribution {
            instinct_ids: vec!["a".to_owned()],
            warned_rules: vec![WarnedRule {
                instinct_id: "w".to_owned(),
                tool_name: "dotnet_build".to_owned(),
            }],
            run_id: Some("run-1".to_owned()),
            requester_user_id: Some("u1".to_owned()),
        };
        let last = FinalResponse {
            footer: "⚠️ Learned rule warned before dotnet_build: Rule".to_owned(),
            response_attribution: attribution.clone(),
        };
        sm.send_visible_assistant_markdown("chat-1", &session, &js("Done."), Some(last))
            .await
            .unwrap();
        assert_eq!(
            listed(&history(&session)),
            parse(r#"[{"role":"assistant","content":"Done."}]"#)
        );
        assert_eq!(
            *channel.markdown.borrow(),
            vec![(
                "chat-1".to_owned(),
                js("Done.\n\n⚠️ Learned rule warned before dotnet_build: Rule"),
                Some(SendMarkdownOptions {
                    response_attribution: Some(attribution)
                })
            )]
        );
    });
}

const REASONED: &str = "<reasoning>\ninternal chain of thought\n</reasoning>\n\nVisible answer";

#[test]
fn strips_reasoning_blocks_before_storing_and_sending_markdown() {
    world(async {
        let (channel, sm) = recording(false);
        let session = chat(&sm, "chat-1");
        sm.send_visible_assistant_markdown("chat-1", &session, &js(REASONED), None)
            .await
            .unwrap();
        assert_eq!(
            listed(&history(&session)),
            parse(r#"[{"role":"assistant","content":"Visible answer"}]"#)
        );
        assert_eq!(
            *channel.markdown.borrow(),
            vec![("chat-1".to_owned(), js("Visible answer"), None)]
        );
    });
}

const SLOW: &str = "Provider is slow, retrying…";

#[test]
fn a_notice_goes_to_the_system_pill_and_is_not_recorded() {
    world(async {
        let (channel, sm) = recording(true);
        let session = chat(&sm, "chat-1");
        sm.send_visible_assistant_notice("chat-1", &session, &js(SLOW))
            .await
            .unwrap();
        assert_eq!(
            *channel.pills.borrow(),
            vec![("chat-1".to_owned(), js(SLOW))]
        );
        assert!(channel.markdown.borrow().is_empty());
        assert!(history(&session).is_empty());
        assert!(visible(&session).is_empty());
    });
}

#[test]
fn a_notice_falls_back_to_markdown_still_not_recorded() {
    world(async {
        let channel = Rc::new(Channel::default());
        let mut d = deps();
        d.channel = channel.clone();
        let sm = manager(d);
        let session = chat(&sm, "chat-1");
        sm.send_visible_assistant_notice("chat-1", &session, &js(SLOW))
            .await
            .unwrap();
        assert_eq!(
            *channel.sent.borrow(),
            vec![("markdown:chat-1".to_owned(), js(SLOW))]
        );
        assert!(history(&session).is_empty());
        assert!(visible(&session).is_empty());
    });
}

#[test]
fn a_notice_is_stripped_of_reasoning_before_the_pill() {
    world(async {
        let (channel, sm) = recording(true);
        let session = chat(&sm, "chat-1");
        sm.send_visible_assistant_notice(
            "chat-1",
            &session,
            &js("<reasoning>\ninternal\n</reasoning>\n\nProvider is slow"),
        )
        .await
        .unwrap();
        assert_eq!(
            *channel.pills.borrow(),
            vec![("chat-1".to_owned(), js("Provider is slow"))]
        );
    });
}

#[test]
fn extract_last_user_message_returns_the_last_user_string() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        user_says(&sm, &session, "first");
        answers(&sm, &session, "response");
        user_says(&sm, &session, "second");
        assert_eq!(said(&sm, &session), js("second"));
    });
}

#[test]
fn extract_last_user_message_is_empty_for_an_empty_session() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        assert_eq!(said(&sm, &session), js(""));
    });
}

#[test]
fn extract_last_user_content_returns_the_raw_block_array() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        let blocks = parse(
            r#"[{"type":"text","text":"inspect this screenshot"},{"type":"image","source":{"type":"url","url":"https://example.com/test.png"}}]"#,
        );
        sm.append_visible_user_message(&session, blocks.clone());
        assert_eq!(said_content(&sm, &session), Some(blocks));
        assert_eq!(said(&sm, &session), js("inspect this screenshot"));
    });
}

const RECALL: &str = "## Relevant Memory: [user] an earlier, unrelated conversation";

#[test]
fn a_recall_on_the_last_user_turn_is_not_what_the_user_said() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        let mut ledger = RecallLedger::default();

        user_says(&sm, &session, "rename the spawner");
        ledger
            .add(&mut session.borrow_mut().messages, &js(RECALL))
            .unwrap();
        assert!(stringified(&history(&session)).contains(RECALL));
        assert_eq!(said(&sm, &session), js("rename the spawner"));

        push(
            &session,
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"tc-1","name":"file_read","input":{}}]}"#,
        );
        push(
            &session,
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"tc-1","content":"ok"}]}"#,
        );
        ledger
            .add(&mut session.borrow_mut().messages, &js(RECALL))
            .unwrap();
        assert!(stringified(&[from_end(&session, 1)]).contains(RECALL));
        assert_eq!(said(&sm, &session), js("rename the spawner"));
        assert_eq!(
            said_content(&sm, &session),
            Some(Value::from("rename the spawner"))
        );
    });
}

fn tool_turn(session: &SessionRef, id: &str) {
    push(
        session,
        &format!(
            r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"{id}","name":"file_read","input":{{}}}}]}}"#
        ),
    );
    push(
        session,
        &format!(
            r###"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"{id}","content":"ok"}},{{"type":"text","text":"[VERIFY] 2 files modified without build check"}},{{"type":"text","text":"## Plan State\n- step 1 done"}}]}}"###
        ),
    );
}

#[test]
fn the_systems_text_on_a_tool_result_turn_is_not_what_the_user_said() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        tool_turn(&session, "tc-1");
        assert_eq!(said(&sm, &session), js(""));

        user_says(&sm, &session, "rename the spawner");
        tool_turn(&session, "tc-2");
        tool_turn(&session, "tc-3");
        assert_eq!(said(&sm, &session), js("rename the spawner"));
    });
}

fn call(session: &SessionRef, id: &str) {
    push(
        session,
        &format!(
            r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"{id}","name":"file_read","input":{{}}}}]}}"#
        ),
    );
}

fn interrupted_answer(id: &str) -> Value {
    Value::Object(
        [
            ("type", Value::from("tool_result")),
            ("tool_use_id", Value::from(id)),
            ("content", Value::from(INTERRUPTED_TOOL_RESULT)),
            ("is_error", Value::Bool(true)),
        ]
        .into_iter()
        .collect(),
    )
}

#[test]
fn a_message_folded_into_an_interrupted_calls_answer_is_what_the_user_said() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        user_says(&sm, &session, "old request");
        answers(&sm, &session, "done");
        call(&session, "tc-9");
        push(&session, r#"{"role":"user","content":"new request"}"#);
        normalized(&session);
        let words = parse(r#"{"type":"text","text":"new request"}"#);
        assert_eq!(
            content(&from_end(&session, 1)),
            &Value::Array(vec![interrupted_answer("tc-9"), words.clone()])
        );
        assert_eq!(said(&sm, &session), js("new request"));
        assert_eq!(said_content(&sm, &session), Some(Value::Array(vec![words])));
    });
}

#[test]
fn an_interrupted_answer_with_nothing_folded_in_is_passed_over() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        user_says(&sm, &session, "rename the spawner");
        call(&session, "x");
        push(
            &session,
            r#"{"role":"assistant","content":"error: message too long"}"#,
        );
        normalized(&session);
        assert_eq!(
            content(&history(&session)[2]),
            &Value::Array(vec![interrupted_answer("x")])
        );
        assert_eq!(said(&sm, &session), js("rename the spawner"));
        assert_eq!(
            said_content(&sm, &session),
            Some(Value::from("rename the spawner"))
        );
    });
}

const GATE_RESULT: &str = r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"ok"},{"type":"text","text":"[VERIFY] gate"}]}"#;

/// The person's request typed between a call and the result that follows it.
fn request_before_result(sm: &SessionManager) -> SessionRef {
    let session = chat(sm, "chat-1");
    user_says(sm, &session, "old request");
    answers(sm, &session, "done");
    call(&session, "a");
    user_says(sm, &session, "new request");
    push(&session, GATE_RESULT);
    session
}

#[test]
fn a_persons_message_before_the_follower_with_a_result_is_what_the_user_said() {
    world(async {
        let sm = manager(deps());
        let session = request_before_result(&sm);
        normalized(&session);
        assert_eq!(content(&from_end(&session, 2)), content(&m(GATE_RESULT)));
        assert_eq!(content(&from_end(&session, 1)), &Value::from("new request"));
        let messages = history(&session);
        assert_eq!(last_task_turn_index(&messages), Some(messages.len() - 1));
        assert_eq!(said(&sm, &session), js("new request"));
    });
}

#[test]
fn a_saved_session_keeps_the_persons_turn_apart_across_a_restart() {
    world(async {
        let sm = manager(deps());
        let session = request_before_result(&sm);
        let text = SessionManager::serialize_session(&session.borrow()).unwrap();
        let restored = SessionManager::deserialize_session(&text).unwrap();
        assert_eq!(
            content(restored.messages.last().unwrap()),
            &Value::from("new request")
        );
        assert_eq!(
            last_task_turn_index(&restored.messages),
            Some(restored.messages.len() - 1)
        );
        let restored = Rc::new(RefCell::new(restored));
        assert_eq!(said(&sm, &restored), js("new request"));

        let saved_folded = format!(
            r#"{{"lastActivity":"{}","messages":[
                {{"role":"user","content":"old request"}},
                {{"role":"assistant","content":"done"}},
                {{"role":"assistant","content":"","tool_calls":[{{"id":"a","name":"file_read","input":{{}}}}]}},
                {{"role":"user","content":[
                    {{"type":"tool_result","tool_use_id":"a","content":"ok"}},
                    {{"type":"text","text":"new request"}},
                    {{"type":"text","text":"[VERIFY] gate"}}]}}]}}"#,
            now_iso()
        );
        let legacy = SessionManager::deserialize_session(&saved_folded).unwrap();
        assert_eq!(legacy.messages.len(), 4);
        assert_eq!(said(&sm, &Rc::new(RefCell::new(legacy))), js("old request"));
    });
}

fn now_iso() -> String {
    sb_js::date::to_iso_string(date_now()).unwrap()
}

#[test]
fn known_limit_an_unmarked_message_folded_before_a_result_is_passed_over() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        user_says(&sm, &session, "old request");
        answers(&sm, &session, "done");
        call(&session, "a");
        push(&session, r#"{"role":"user","content":"new request"}"#);
        push(&session, GATE_RESULT);
        normalized(&session);
        assert_eq!(
            content(&from_end(&session, 1)),
            &parse(
                r#"[{"type":"tool_result","tool_use_id":"a","content":"ok"},{"type":"text","text":"new request"},{"type":"text","text":"[VERIFY] gate"}]"#
            )
        );
        assert_eq!(said(&sm, &session), js("old request"));
    });
}

#[test]
fn a_user_turn_holding_only_a_recall_is_passed_over() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        let mut ledger = RecallLedger::default();
        user_says(&sm, &session, "rename the spawner");
        answers(&sm, &session, "**Plan**\n\n1. Rename the spawner.");
        ledger
            .add(&mut session.borrow_mut().messages, &js(RECALL))
            .unwrap();
        assert!(role_is(&from_end(&session, 1), "user"));
        assert!(stringified(&[from_end(&session, 1)]).contains(RECALL));
        assert_eq!(said(&sm, &session), js("rename the spawner"));
        assert_eq!(
            said_content(&sm, &session),
            Some(Value::from("rename the spawner"))
        );
    });
}

#[test]
fn trim_session_returns_nothing_under_the_limit() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        user_says(&sm, &session, "hello");
        assert!(sm.trim_session(&session, 10).unwrap().is_empty());
    });
}

#[test]
fn trim_session_removes_the_oldest_messages() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-1");
        for i in 1..=3 {
            user_says(&sm, &session, &format!("user-{i}"));
            answers(&sm, &session, &format!("assistant-{i}"));
        }
        let trimmed = sm.trim_session(&session, 4).unwrap();
        assert!(history(&session).len() < 6);
        assert!(!trimmed.is_empty());
    });
}

fn blocks(message: &Message) -> Vec<Value> {
    content(message)
        .as_array()
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn text_member(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn call_ids(message: &Message) -> Vec<String> {
    member(message, "tool_calls")
        .as_array()
        .map(|calls| calls.iter().map(|c| text_member(c, "id")).collect())
        .unwrap_or_default()
}

fn assert_valid_head(session: &SessionRef) {
    let messages = history(session);
    let Some(head) = messages.first() else {
        return;
    };
    assert!(role_is(head, "user"), "head role");
    assert!(
        !blocks(head)
            .iter()
            .any(|b| text_member(b, "type") == "tool_result"),
        "head is an orphaned tool_result"
    );
}

fn loop_pair(i: usize) -> [Message; 2] {
    [
        m(&format!(
            r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"call-{i}","type":"function","function":{{"name":"t","arguments":"{{}}"}}}}]}}"#
        )),
        m(&format!(
            r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"call-{i}","content":"ok"}}]}}"#
        )),
    ]
}

fn tool_only_session(sm: &SessionManager, pairs: usize) -> SessionRef {
    let session = chat(sm, "chat-trim");
    user_says(sm, &session, "kick off");
    for i in 0..pairs {
        session.borrow_mut().messages.extend(loop_pair(i));
    }
    session
}

#[test]
fn repairs_the_head_when_the_hard_cap_force_trims() {
    world(async {
        let sm = manager(deps());
        let session = tool_only_session(&sm, 12);
        let before = history(&session).len();
        let trimmed = sm.trim_session(&session, 4).unwrap();
        assert!(!trimmed.is_empty());
        assert!(history(&session).len() < before);
        assert_valid_head(&session);
    });
}

#[test]
fn never_leaves_an_assistant_turn_leading_the_history() {
    world(async {
        let sm = manager(deps());
        let session = tool_only_session(&sm, 20);
        sm.trim_session(&session, 3).unwrap();
        assert_valid_head(&session);
    });
}

#[test]
fn a_hard_cap_trim_of_a_tool_loop_keeps_the_task_turn_and_newest_pairs() {
    world(async {
        let sm = manager(deps());
        let session = tool_only_session(&sm, 60);
        let trimmed = sm.trim_session(&session, 40).unwrap();

        let kick = Value::from("kick off");
        assert!(visible(&session).iter().any(|v| content(v) == &kick));

        let messages = history(&session);
        assert!(!trimmed.is_empty());
        assert!(messages.len() <= 40);
        assert_eq!(content(&messages[0]), &kick);
        assert_valid_head(&session);
        let tail = &messages[messages.len() - 4..];
        let roles: Vec<bool> = tail.iter().map(|m| role_is(m, "assistant")).collect();
        assert_eq!(roles, [true, false, true, false]);
        assert!(role_is(&tail[1], "user") && role_is(&tail[3], "user"));
        assert_eq!(
            call_ids(&tail[2]).first().map(String::as_str),
            Some("call-59")
        );
        assert!(stringified(&[tail[3].clone()]).contains("call-59"));
        for i in 1..messages.len() {
            for block in blocks(&messages[i]) {
                if text_member(&block, "type") != "tool_result" {
                    continue;
                }
                assert!(
                    call_ids(&messages[i - 1]).contains(&text_member(&block, "tool_use_id")),
                    "tool_result at {i} answers a tool_use right before it"
                );
            }
        }
        assert_eq!(trimmed.len() + messages.len(), 121);
        assert!(!trimmed.iter().any(|m| content(m) == &kick));
    });
}

#[test]
fn keeps_a_multimodal_user_turn_as_a_valid_head() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-mm");
        for i in 0..6 {
            user_says(&sm, &session, &format!("user-{i}"));
            answers(&sm, &session, &format!("assistant-{i}"));
        }
        push(
            &session,
            r#"{"role":"user","content":[{"type":"text","text":"look at this"},{"type":"image","source":{}}]}"#,
        );
        answers(&sm, &session, "seen");
        sm.trim_session(&session, 4).unwrap();
        assert_valid_head(&session);
        assert!(
            history(&session)
                .iter()
                .any(|m| { blocks(m).iter().any(|b| text_member(b, "type") == "image") })
        );
    });
}

#[test]
fn removed_messages_leave_the_visible_transcript() {
    world(async {
        let sm = manager(deps());
        let session = tool_only_session(&sm, 12);
        let removed = sm.trim_session(&session, 4).unwrap();
        for message in &removed {
            assert!(!holds(&visible(&session), message));
        }
    });
}

fn assert_visible_follows_trim(session: &SessionRef, before: &[Message], removed: &[Message]) {
    assert!(!removed.is_empty(), "the fixture trims visible messages");
    for message in removed {
        assert!(holds(before, message), "a removed message was visible");
        assert!(!holds(&visible(session), message));
    }
    let messages = history(session);
    let kept: Vec<Message> = before
        .iter()
        .filter(|m| holds(&messages, m))
        .cloned()
        .collect();
    assert!(!kept.is_empty());
    assert!(same_list(&visible(session), &kept));
}

#[test]
fn a_hard_cap_trim_drops_both_removed_spans_from_the_visible_transcript() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-trim-visible");
        let mut all = messages(&parse(
            r#"[{"role":"user","content":[{"type":"tool_result","tool_use_id":"call-old","content":"stale"}]},{"role":"user","content":"kick off"}]"#,
        ));
        for i in 0..12 {
            all.extend(loop_pair(i));
        }
        session.borrow_mut().messages.extend(all.iter().cloned());
        session.borrow_mut().visible_messages = Some(all.clone());

        let removed = sm.trim_session(&session, 4).unwrap();

        assert_eq!(content(&history(&session)[0]), &Value::from("kick off"));
        assert!(holds(&removed, &all[0]));
        assert!(holds(&removed, &all[2]));
        assert_visible_follows_trim(&session, &all, &removed);
    });
}

#[test]
fn a_safe_boundary_trim_drops_removed_messages_from_the_visible_transcript() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-trim-soft");
        for i in 0..6 {
            user_says(&sm, &session, &format!("user-{i}"));
            answers(&sm, &session, &format!("assistant-{i}"));
        }
        let before = visible(&session);
        assert!(same_list(&before, &history(&session)));
        let removed = sm.trim_session(&session, 4).unwrap();
        assert_visible_follows_trim(&session, &before, &removed);
    });
}

#[test]
fn pending_plan_review_text_is_none_without_a_gate() {
    world(async {
        let sm = manager(deps());
        assert_eq!(sm.get_pending_plan_review_visible_text("chat-1"), None);
    });
}

#[test]
fn pending_plan_review_text_formats_the_plan() {
    world(async {
        let mut d = deps();
        d.interaction_policy = Rc::new(Policy(Some(InteractionGateState {
            kind: "plan-review-required",
            reason: js(""),
            requested_at: 0.0,
            blocks_write: true,
            plan_text: Some(js("Step 1\nStep 2")),
            requested_by: String::new(),
        })));
        let sm = manager(d);
        let result = sm
            .get_pending_plan_review_visible_text("chat-1")
            .unwrap()
            .to_string_lossy();
        assert!(result.contains("Plan review requested"));
        assert!(result.contains("Step 1"));
        assert!(result.contains("Step 2"));
    });
}

fn rejection_turn(session: &SessionRef, text: &str) {
    push(
        session,
        &format!(
            r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"tc-1","content":"{text}"}}]}}"#
        ),
    );
}

fn rejection_text(sm: &SessionManager, session: &SessionRef, draft: &str) -> Option<String> {
    sm.get_pending_self_managed_write_rejection_visible_text(session, Some(&js(draft)), None)
        .unwrap()
        .map(|t| t.to_string_lossy())
}

#[test]
fn surfaces_a_write_rejection_on_a_low_signal_ack() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-wr");
        rejection_turn(
            &session,
            "Self-managed write review rejected (autonomous mode) for 'shell_exec': rm is destructive. Choose a safer bounded operation.",
        );
        let result = rejection_text(&sm, &session, "Done.").expect("a text");
        assert!(result.contains("rejected by autonomous safety review"));
        assert!(result.contains("shell_exec"));
        assert!(result.contains("rm is destructive"));
    });
}

#[test]
fn no_rejection_text_when_the_draft_carries_real_content() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-wr2");
        rejection_turn(
            &session,
            "Self-managed write review rejected (auto) for 'x': y. Choose a safer bounded operation.",
        );
        assert_eq!(
            rejection_text(
                &sm,
                &session,
                "I found a safer approach: patch only the config line."
            ),
            None
        );
    });
}

#[test]
fn no_rejection_text_without_a_rejection_block() {
    world(async {
        let sm = manager(deps());
        let session = chat(&sm, "chat-wr3");
        assert_eq!(rejection_text(&sm, &session, "Done."), None);
    });
}

fn idle_for_two_hours(sm: &SessionManager) {
    let session = chat(sm, "chat-1");
    session.borrow_mut().last_activity = date_now() - 2.0 * 3_600_000.0;
}

#[test]
fn cleanup_sessions_removes_expired_sessions() {
    world(async {
        let sm = manager(deps());
        idle_for_two_hours(&sm);
        sm.cleanup_sessions(Some(3_600_000.0)).unwrap();
        assert!(!sm.sessions.borrow().contains_key("chat-1"));
    });
}

#[test]
fn cleanup_sessions_skips_locked_sessions() {
    world(async {
        let sm = manager(deps());
        idle_for_two_hours(&sm);
        let lock: Task<()> = Task::pending();
        lock.settle(());
        sm.session_locks
            .borrow_mut()
            .insert("chat-1".to_owned(), lock);
        sm.cleanup_sessions(Some(3_600_000.0)).unwrap();
        assert!(sm.sessions.borrow().contains_key("chat-1"));
    });
}

// session disk persistence

fn round_trip(session: &Session) -> Option<Session> {
    SessionManager::deserialize_session(&SessionManager::serialize_session(session).unwrap())
}

fn session_of(list: &str, age_ms: f64) -> Session {
    Session {
        messages: messages(&parse(list)),
        visible_messages: Some(Vec::new()),
        last_activity: date_now() - age_ms,
        ..Session::default()
    }
}

/// A session file with `extra` members beside one user message.
fn file_with(extra: &str) -> Session {
    let text = format!(
        r#"{{"messages":[{{"role":"user","content":"hi"}}],"lastActivity":"{}"{extra}}}"#,
        now_iso()
    );
    SessionManager::deserialize_session(&text).expect("restored")
}

#[test]
fn round_trips_a_session() {
    let mut session = session_of(
        r#"[{"role":"user","content":"hello"},{"role":"assistant","content":"hi there"}]"#,
        60_000.0,
    );
    session.visible_messages = None;
    session.conversation_scope = Some(Value::from("scope-1"));
    session.last_journal_snapshot = Some(parse(r#"{"learnedInsights":["test insight"]}"#));
    let restored = round_trip(&session).expect("restored");
    assert_eq!(restored.messages.len(), 2);
    assert_eq!(content(&restored.messages[0]), &Value::from("hello"));
    assert_eq!(restored.conversation_scope, Some(Value::from("scope-1")));
    let insights = restored.last_journal_snapshot.unwrap();
    assert!(
        insights
            .get("learnedInsights")
            .and_then(Value::as_array)
            .unwrap()
            .contains(&Value::from("test insight"))
    );
}

#[test]
fn caps_serialized_messages_at_50() {
    let mut session = session_of("[]", 0.0);
    session.messages = (0..80)
        .map(|i| m(&format!(r#"{{"role":"user","content":"msg-{i}"}}"#)))
        .collect();
    let restored = round_trip(&session).expect("restored");
    assert_eq!(restored.messages.len(), 50);
    assert_eq!(content(&restored.messages[0]), &Value::from("msg-30"));
}

#[test]
fn a_restored_tool_heavy_session_opens_with_a_valid_head() {
    let mut session = session_of(r#"[{"role":"user","content":"go"}]"#, 0.0);
    for i in 0..30 {
        session.messages.push(m(&format!(
            r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"t{i}","name":"file_read","input":{{"path":"f{i}"}}}}]}}"#
        )));
        session.messages.push(m(&format!(
            r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t{i}","content":"x{i}"}}]}}"#
        )));
    }
    session
        .messages
        .push(m(r#"{"role":"assistant","content":"done"}"#));
    let restored = round_trip(&session).expect("restored");

    let messages = &restored.messages;
    assert!(role_is(&messages[0], "user"));
    let is_result = |b: &Value| text_member(b, "type") == "tool_result";
    assert!(!blocks(&messages[0]).iter().any(is_result));
    for (i, message) in messages.iter().enumerate() {
        if !role_is(message, "user") {
            continue;
        }
        for block in blocks(message).iter().filter(|b| is_result(b)) {
            let previous = &messages[i - 1];
            assert!(
                role_is(previous, "assistant")
                    && call_ids(previous).contains(&text_member(block, "tool_use_id"))
            );
        }
    }
    assert_eq!(
        value_of(messages.last().unwrap()),
        parse(r#"{"role":"assistant","content":"done"}"#)
    );
}

#[test]
fn repairs_a_file_written_before_the_cut_was_safe() {
    let legacy = format!(
        r#"{{"messages":[{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t5","content":"orphaned"}}]}},{{"role":"assistant","content":"","tool_calls":[{{"id":"t6","name":"file_read","input":{{}}}}]}},{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t6","content":"ok"}},null,42]}}],"lastActivity":"{}"}}"#,
        now_iso()
    );
    let restored = SessionManager::deserialize_session(&legacy).expect("restored");
    assert!(role_is(&restored.messages[0], "user"));
    let head = stringified(&restored.messages[..1]);
    assert!(head.contains("orphaned"));
    assert!(!head.contains("tool_result"));
    assert_eq!(
        content(&restored.messages[2]),
        &parse(r#"[{"type":"tool_result","tool_use_id":"t6","content":"ok"}]"#)
    );
}

#[test]
fn returns_none_for_expired_sessions() {
    let session = session_of(r#"[{"role":"user","content":"old"}]"#, 25.0 * 3_600_000.0);
    assert!(round_trip(&session).is_none());
}

#[test]
fn returns_none_for_corrupt_json() {
    assert!(SessionManager::deserialize_session("{corrupt json!!!").is_none());
}

#[test]
fn round_trips_the_reflection_override_count() {
    let mut session = session_of(r#"[{"role":"user","content":"hi"}]"#, 60_000.0);
    session.reflection_override_count = Some(3.0);
    let restored = round_trip(&session).expect("restored");
    assert_eq!(restored.reflection_override_count, Some(3.0));
}

#[test]
fn a_legacy_file_has_reflection_override_count_zero() {
    let restored = file_with(r#","conversationScope":"legacy-scope""#);
    assert_eq!(restored.reflection_override_count, Some(0.0));
}

#[test]
fn an_invalid_reflection_override_count_becomes_zero() {
    let restored = file_with(r#","reflectionOverrideCount":"not-a-number""#);
    assert_eq!(restored.reflection_override_count, Some(0.0));
}

#[test]
fn round_trips_the_compaction_summary() {
    let summary = "[Compacted conversation summary — 12 messages removed]";
    let mut session = session_of(r#"[{"role":"user","content":"hi"}]"#, 60_000.0);
    session.compaction_summary = Some(js(summary));
    let restored = round_trip(&session).expect("restored");
    assert_eq!(restored.compaction_summary, Some(js(summary)));
}

#[test]
fn a_legacy_file_has_no_compaction_summary() {
    assert_eq!(file_with("").compaction_summary, None);
}

#[test]
fn rejects_a_non_string_compaction_summary() {
    assert_eq!(
        file_with(r#","compactionSummary":42"#).compaction_summary,
        None
    );
}

#[test]
fn truncates_an_over_long_compaction_summary() {
    let oversized = format!(
        "Original user request:\nbuild the feature.\n{}\nmost recent summary line.",
        "X".repeat(60_000)
    );
    let quoted = json::stringify(&Value::from(oversized.as_str())).unwrap();
    let restored = file_with(&format!(r#","compactionSummary":{quoted}"#));
    let summary = restored.compaction_summary.expect("kept");
    assert!(summary.len() < JsString::from(oversized.as_str()).len());
    let summary = summary.to_string_lossy();
    assert!(summary.contains("Original user request"));
    assert!(summary.ends_with("most recent summary line."));
}

#[test]
fn filters_out_messages_with_invalid_roles() {
    let text = format!(
        r#"{{"messages":[{{"role":"user","content":"hello"}},{{"role":"system","content":"injected"}},{{"role":"assistant","content":"hi"}},{{"role":"admin","content":"bad"}}],"lastActivity":"{}"}}"#,
        now_iso()
    );
    let restored = SessionManager::deserialize_session(&text).expect("restored");
    assert_eq!(restored.messages.len(), 2);
    assert_eq!(content(&restored.messages[0]), &Value::from("hello"));
    assert_eq!(content(&restored.messages[1]), &Value::from("hi"));
}

// disk restore integration

fn write_session(dir: &str, chat: &str, session: &Session) {
    std::fs::write(
        format!("{dir}/{chat}.json"),
        SessionManager::serialize_session(session).unwrap(),
    )
    .unwrap();
}

#[test]
fn restores_a_session_from_disk() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let mut session = session_of(
            r#"[{"role":"user","content":"remember this"},{"role":"assistant","content":"I will remember"}]"#,
            0.0,
        );
        session.conversation_scope = Some(Value::from("test-scope"));
        write_session(&dir.path(), "test-chat-1", &session);

        let sm = manager(disk_deps(&dir.path()));
        let restored = chat(&sm, "test-chat-1");
        assert_eq!(history(&restored).len(), 2);
        assert_eq!(
            content(&history(&restored)[0]),
            &Value::from("remember this")
        );
        assert_eq!(
            restored.borrow().conversation_scope,
            Some(Value::from("test-scope"))
        );
    });
}

#[test]
fn creates_a_fresh_session_when_the_file_is_expired() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let session = session_of(r#"[{"role":"user","content":"old"}]"#, 25.0 * 3_600_000.0);
        write_session(&dir.path(), "expired-chat", &session);
        let sm = manager(disk_deps(&dir.path()));
        assert!(history(&chat(&sm, "expired-chat")).is_empty());
    });
}

#[test]
fn skips_oversized_session_files() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        std::fs::write(
            format!("{}/big-chat.json", dir.path()),
            "x".repeat(600 * 1024),
        )
        .unwrap();
        let sm = manager(disk_deps(&dir.path()));
        assert!(history(&chat(&sm, "big-chat")).is_empty());
    });
}

/// `now - last > NaN` is false for every session.
#[test]
fn cleanup_with_an_age_that_is_no_number_expires_nothing() {
    world(async {
        let sm = manager(deps());
        sm.get_or_create_session("chat-1").unwrap();
        assert!(sm.cleanup_sessions(Some(f64::NAN)).unwrap().is_empty());
        assert!(sm.sessions.borrow().contains_key("chat-1"));
    });
}
