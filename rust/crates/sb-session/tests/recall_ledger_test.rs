//! `agents/recall-ledger.test.ts`.

#![allow(clippy::unwrap_used)]

mod mock_memory;
mod support;

use std::rc::Rc;

use mock_memory::Memory;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_session::agents::message::{Message, assistant, user};
use sb_session::agents::recall_ledger::{
    RECALL_LEDGER_MAX_CHARS, RecallLedger, keep_recalls, without_recalled_memory,
};
use sb_session::agents::session_compaction::{CompactionOptions, compact_session};
use support::{deps, listed, manager, messages, parse};

const RECALL: &str =
    "## Recalled during this task\n\n## Relevant Memory\nThe kiln schedule lives in kilns.toml.";
const FIRE: &str = "Fire the next batch";

/// One tool step as the loop stores it: the assistant's call, then the user turn holding its
/// result.
fn tool_step(n: usize) -> Vec<Message> {
    messages(&parse(&format!(
        r#"[{{"role":"assistant","content":"Reading glaze {n}","tool_calls":[{{"id":"c{n}","name":"file_read","input":{{"path":"glaze-{n}.md"}}}}]}},
            {{"role":"user","content":[{{"type":"tool_result","tool_use_id":"c{n}","content":"glaze {n} notes"}}]}}]"#
    )))
}

fn start_of_run() -> Vec<Message> {
    vec![user(FIRE)]
}

fn js(text: &str) -> JsString {
    JsString::from(text)
}

fn ledger() -> RecallLedger {
    RecallLedger::new(RECALL_LEDGER_MAX_CHARS)
}

fn add(ledger: &mut RecallLedger, messages: &mut Vec<Message>, recall: &str) {
    ledger.add(messages, &js(recall)).unwrap();
}

fn text(messages: &[Message]) -> String {
    json::stringify(&listed(messages)).unwrap()
}

fn one_text(message: &Message) -> String {
    text(std::slice::from_ref(message))
}

fn content(message: &Message) -> &Value {
    message.get("content").expect("a content")
}

fn content_text(message: &Message) -> String {
    content(message)
        .as_str()
        .expect("a text content")
        .to_string_lossy()
}

fn role(message: &Message) -> String {
    message
        .get("role")
        .and_then(Value::as_str)
        .expect("a role")
        .to_string_lossy()
}

fn times(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

fn compact(history: &[Message]) -> Vec<Message> {
    let result = compact_session(
        history,
        &CompactionOptions {
            max_tokens: 200.0,
            preserve_recent: Some(4),
            max_groups: Some(20),
            previous_summary: None,
        },
    )
    .unwrap();
    assert!(result.compacted);
    result.messages
}

#[test]
fn appends_a_recall_to_the_turn_about_to_be_sent_inside_its_markers() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    history.extend(tool_step(1));
    add(&mut ledger, &mut history, RECALL);

    assert_eq!(history.len(), 3);
    let last = content(&history[2]).as_array().expect("blocks");
    assert_eq!(last[0].get("type"), Some(&Value::from("tool_result")));
    let block = last[1]
        .get("text")
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy();
    // `^<!-- strada:recall \S+#1 -->\n## Recalled during this task`
    let (key, after) = block
        .strip_prefix("<!-- strada:recall ")
        .and_then(|rest| rest.split_once(" -->\n"))
        .expect("an opening marker");
    assert!(sb_js::len16(key) > 2 && key.ends_with("#1") && !key.contains(char::is_whitespace));
    assert!(after.starts_with("## Recalled during this task"));
    // `<!-- \/strada:recall \S+#1 -->$`
    let closing = block
        .strip_suffix(" -->")
        .and_then(|rest| rest.rsplit_once("<!-- /strada:recall "))
        .expect("a closing marker")
        .1;
    assert!(
        sb_js::len16(closing) > 2
            && closing.ends_with("#1")
            && !closing.contains(char::is_whitespace)
    );
}

#[test]
fn keeps_the_recall_in_front_of_the_model_through_64_tool_steps() {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    sb_rt::run(async {
        let mut ledger = ledger();
        let sm = manager(deps());
        let session = sm.get_or_create_session("chat-kiln").unwrap();
        session.borrow_mut().messages = start_of_run();
        let mut trims = 0;
        for step in 1..=64 {
            session.borrow_mut().messages.extend(tool_step(step));
            if step == 3 {
                add(&mut ledger, &mut session.borrow_mut().messages, RECALL);
            }
            // What the port does before every call: trim, then restore.
            if !sm.trim_session(&session, 40).unwrap().is_empty() {
                trims += 1;
            }
            ledger.restore(&mut session.borrow_mut().messages).unwrap();
            if step >= 3 {
                assert!(
                    text(&session.borrow().messages).contains("kilns.toml"),
                    "{step}"
                );
            }
        }
        assert!(trims > 0);
        // Restored once per trim that dropped it, never piled up.
        assert_eq!(times(&text(&session.borrow().messages), "kilns.toml"), 1);
    })
    .unwrap();
}

#[test]
fn changes_nothing_while_the_history_still_holds_the_recall() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    history.extend(tool_step(1));
    add(&mut ledger, &mut history, RECALL);
    history.extend(tool_step(2));
    let before = text(&history);

    assert_eq!(ledger.restore(&mut history).unwrap(), 0);
    assert_eq!(text(&history), before);
}

#[test]
fn puts_back_a_recall_that_compaction_summarized_away() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    history.extend(tool_step(1));
    add(&mut ledger, &mut history, RECALL);
    for step in 2..=12 {
        history.extend(tool_step(step));
    }
    let mut history = compact(&history);
    assert!(!text(&history).contains("kilns.toml"));

    assert_eq!(ledger.restore(&mut history).unwrap(), 1);
    assert!(one_text(history.last().unwrap()).contains("kilns.toml"));
}

#[test]
fn counts_a_recall_that_compaction_cut_short_as_held() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    add(&mut ledger, &mut history, RECALL);
    let held = content_text(&history[0]);
    let (cut, _) = held.split_once("kilns").unwrap();
    history[0] = user(format!("{cut}\n[\u{2026} truncated to fit the context window]").as_str());

    assert_eq!(ledger.restore(&mut history).unwrap(), 0);
}

#[test]
fn opens_a_user_turn_for_the_recall_when_a_trim_left_the_history_empty() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    add(&mut ledger, &mut history, RECALL);
    history.clear();
    assert_eq!(ledger.restore(&mut history).unwrap(), 1);
    assert_eq!(history.len(), 1);
    assert_eq!(role(&history[0]), "user");
    assert!(text(&history).contains("kilns.toml"));

    let mut awaiting = tool_step(2);
    awaiting.truncate(1);
    assert_eq!(ledger.restore(&mut awaiting).unwrap(), 0);
    assert_eq!(awaiting.len(), 1);
    awaiting.push(tool_step(2).remove(1));
    assert_eq!(ledger.restore(&mut awaiting).unwrap(), 1);
}

#[test]
fn does_not_take_another_runs_recall_with_the_same_number_for_its_own() {
    let mut earlier_run = ledger();
    let mut history = start_of_run();
    add(
        &mut earlier_run,
        &mut history,
        "## Recalled during this task\n\nan older note",
    );
    let mut this_run = ledger();
    let mut due = messages(&parse(
        r#"[{"role":"assistant","content":"x","tool_calls":[{"id":"c","name":"n","input":{}}]}]"#,
    ));
    add(&mut this_run, &mut due, RECALL);

    assert_eq!(this_run.restore(&mut history).unwrap(), 1);
    assert!(text(&history).contains("kilns.toml"));
}

#[test]
fn stops_restoring_the_oldest_recalls_past_its_budget_never_the_newest() {
    let mut ledger = RecallLedger::new(300);
    let mut history = start_of_run();
    add(
        &mut ledger,
        &mut history,
        &format!("first {}", "a".repeat(150)),
    );
    add(
        &mut ledger,
        &mut history,
        &format!("second {}", "b".repeat(150)),
    );
    add(
        &mut ledger,
        &mut history,
        &format!("third {}", "c".repeat(400)),
    );
    history.splice(0..1, [user(FIRE)]);

    assert_eq!(ledger.restore(&mut history).unwrap(), 1);
    assert!(text(&history).contains("third"));
    assert!(!text(&history).contains("second"));
}

#[test]
fn puts_back_each_recall_the_compaction_dropped_once() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    history.extend(tool_step(1));
    add(&mut ledger, &mut history, RECALL);
    for step in 2..=12 {
        history.extend(tool_step(step));
    }
    add(
        &mut ledger,
        &mut history,
        "## Recalled during this task\n\nThe glaze cools for six hours.",
    );
    let mut compacted = compact(&history);
    assert!(!text(&compacted).contains("kilns.toml"));
    assert!(text(&compacted).contains("six hours"));

    assert_eq!(keep_recalls(&history, &mut compacted).unwrap(), 1);
    assert!(one_text(compacted.last().unwrap()).contains("kilns.toml"));
    assert_eq!(times(&text(&compacted), "six hours"), 1);
    // Nothing left to carry: a second pass changes nothing.
    assert_eq!(keep_recalls(&history, &mut compacted).unwrap(), 0);
}

#[test]
fn closes_a_recall_an_earlier_compaction_cut() {
    let mut ledger = ledger();
    let mut history = start_of_run();
    add(&mut ledger, &mut history, RECALL);
    let held = content_text(&history[0]);
    let (cut, _) = held.split_once("kilns").unwrap();
    history[0] = user(format!("{cut}kilns").as_str());
    let mut compacted = vec![user("Then glaze the second shelf")];

    assert_eq!(keep_recalls(&history, &mut compacted).unwrap(), 1);
    assert!(text(&compacted).contains("kilns"));
    compacted[0] =
        user(format!("{}\n\nAlso check the vents", content_text(&compacted[0])).as_str());
    assert_eq!(
        content(&without_recalled_memory(&compacted).unwrap()[0]),
        &Value::from("Then glaze the second shelf\n\nAlso check the vents")
    );
}

#[test]
fn takes_every_marked_recall_out_of_string_and_block_content() {
    let mut ledger = ledger();
    let mut plain = start_of_run();
    add(&mut ledger, &mut plain, RECALL);
    let mut blocks = tool_step(1);
    add(&mut ledger, &mut blocks, RECALL);
    let cut = user(
        "Glaze notes\n\n<!-- strada:recall ab12cd34#9 -->\n## Recalled during this task\nkilns.to",
    );
    let untouched = assistant("Batch two is ready.");
    let mut input = plain;
    input.extend(blocks);
    input.extend([cut, untouched.clone()]);
    let before = text(&input);

    let stored = without_recalled_memory(&input).unwrap();

    assert!(!text(&stored).contains("kilns"));
    assert!(!text(&stored).contains("strada:recall"));
    assert_eq!(content(&stored[0]), &Value::from(FIRE));
    assert_eq!(
        content(&stored[2]),
        &parse(r#"[{"type":"tool_result","tool_use_id":"c1","content":"glaze 1 notes"}]"#)
    );
    assert_eq!(content(&stored[3]), &Value::from("Glaze notes"));
    assert!(Rc::ptr_eq(&stored[4], &untouched));
    assert_eq!(text(&input), before);
}

#[test]
fn is_what_persist_session_to_memory_hands_to_memory() {
    sb_rt::run(async {
        let memory = Rc::new(Memory::default());
        let mut deps = deps();
        deps.memory_manager = Some(memory.clone());
        let sm = manager(deps);
        let mut history = start_of_run();
        history.extend(tool_step(1));
        add(&mut ledger(), &mut history, RECALL);
        history.push(assistant("Batch fired."));

        sm.persist_session_to_memory("chat-kiln", &history, true, None, None)
            .expect("the call")
            .await
            .unwrap();

        let stored = memory.stored.borrow();
        assert_eq!(stored.len(), 1);
        let (_, transcript, fields) = &stored[0];
        let transcript = transcript.to_string_lossy();
        assert!(transcript.contains(FIRE));
        assert!(transcript.contains("Batch fired."));
        assert!(!transcript.contains("kilns.toml"));
        let fields = fields.clone().expect("fields");
        let said: Vec<String> = fields
            .user_message
            .iter()
            .chain(&fields.assistant_message)
            .chain(fields.tags.iter().flatten())
            .map(JsString::to_string_lossy)
            .chain(fields.user_id.clone())
            .collect();
        assert!(!said.is_empty());
        assert!(said.iter().all(|s| !s.contains("kilns.toml")), "{said:?}");
    })
    .unwrap();
}
