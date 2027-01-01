//! Telegram against the fake: a message and its answer, a file, a refused user, a dropped
//! connection.

use sb_js::json::Value;

use super::chat::{self, Fake};
use super::run::{self, Ran};
use super::world;

const TEXT: &str = r#"{"do":"update","update":{"message":{"message_id":1,"date":1767225600,"chat":{"id":111,"type":"private"},"from":{"id":111,"is_bot":false,"first_name":"Ada"},"text":"What does this project hold?"}}}"#;
const FILE: &str = r#"{"do":"update","update":{"message":{"message_id":2,"date":1767225601,"chat":{"id":111,"type":"private"},"from":{"id":111,"is_bot":false,"first_name":"Ada"},"caption":"Read this file.","document":{"file_id":"f1","file_unique_id":"u1","file_name":"notes.txt","mime_type":"text/plain","file_size":15}}}}"#;
const STRANGER: &str = r#"{"do":"update","update":{"message":{"message_id":3,"date":1767225602,"chat":{"id":999,"type":"private"},"from":{"id":999,"is_bot":false,"first_name":"Eve"},"text":"Let me in."}}}"#;
const RUN: &str = r#"{"do":"update","update":{"message":{"message_id":5,"date":1767225604,"chat":{"id":111,"type":"private"},"from":{"id":111,"is_bot":false,"first_name":"Ada"},"text":"/run echo invented"}}}"#;
const AGAIN: &str = r#"{"do":"update","update":{"message":{"message_id":4,"date":1767225603,"chat":{"id":111,"type":"private"},"from":{"id":111,"is_bot":false,"first_name":"Ada"},"text":"Are you still there?"}}}"#;

fn sent(log: &[String], part: &str) -> usize {
    log.iter()
        .filter(|l| l.contains("\"method\":\"sendMessage\"") && l.contains(part))
        .count()
}

fn polls(log: &[String]) -> usize {
    log.iter().filter(|l| l.contains("getUpdates")).count()
}

/// The first button of the question the daemon asked, as a JSON string.
fn button(log: &[String]) -> String {
    let line = log
        .iter()
        .find(|l| l.contains("inline_keyboard"))
        .expect("the question");
    let data = line
        .split_once(r#""callback_data":""#)
        .and_then(|(_, rest)| rest.split_once('"'))
        .expect("a button")
        .0;
    format!("\"{data}\"")
}

fn press(id: u32, name: &str, data: &str) -> String {
    format!(
        r#"{{"do":"update","update":{{"callback_query":{{"id":"cb{id}","chat_instance":"c","from":{{"id":{id},"is_bot":false,"first_name":"{name}"}},"message":{{"message_id":7099,"date":1767225605,"chat":{{"id":111,"type":"private"}}}},"data":{data}}}}}}}"#
    )
}

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("telegram").with_sink(answers).unwrap();
    let web = world::free_port();
    let token = ["123456:", "invented-bot-token-of-no-one"].concat();
    let fake = Fake::start();
    let port = fake.port.to_string();
    let fence = format!("{web},{port}");
    let mut input = world::input(
        &bench,
        web,
        &[
            ("TELEGRAM_BOT_TOKEN", &token),
            ("ALLOWED_TELEGRAM_USER_IDS", "111"),
            ("SB_FAKE_CHAT", &port),
            ("SB_FENCE_LOCAL", &fence),
        ],
    );
    input.args = ["start", "--channel", "telegram"]
        .map(str::to_owned)
        .to_vec();
    let places = [(port.clone(), "<chat>")];
    run::compare(&bench, web, "telegram", &run::not_web(), &places, |side| {
        fake.tell(r#"{"do":"reset"}"#);
        let effects = bench.drive(&chat::redirected(side), &input, |running| {
            fake.until(running, "the first poll", |log| {
                log.iter().any(|l| l.contains("getUpdates"))
            })?;
            super::script::settle(running)?;
            fake.tell(TEXT);
            fake.until(running, "the answer", |log| {
                sent(log, "Recorded reply.") == 1
            })?;
            super::script::settle(running)?;
            fake.tell(r#"{"do":"file","path":"/file/doc/f1","content":"invented notes\n"}"#);
            fake.tell(FILE);
            fake.until(running, "the file's answer", |log| {
                sent(log, "Recorded reply.") == 2
            })?;
            super::script::settle(running)?;
            fake.tell(STRANGER);
            fake.until(running, "the refusal", |log| {
                sent(log, "not authorized") == 1
            })?;
            super::script::settle(running)?;
            let asked = polls(&fake.log());
            let dropped = fake.tell(r#"{"do":"drop"}"#);
            assert!(
                dropped.get("dropped").and_then(Value::as_number) >= Some(1.0),
                "no poll to drop"
            );
            fake.until(running, "a poll after the drop", |log| polls(log) > asked)?;
            fake.tell(AGAIN);
            fake.until(running, "the answer after the drop", |log| {
                sent(log, "Recorded reply.") == 3
            })?;
            super::script::settle(running)?;
            fake.tell(RUN);
            fake.until(running, "the question", |log| {
                sent(log, "inline_keyboard") == 1
            })?;
            super::script::settle(running)?;
            let data = button(&fake.log());
            fake.tell(&press(999, "Eve", &data));
            fake.until(running, "the refused press", |log| {
                sent(log, "not authorized") == 2
            })?;
            fake.tell(&press(111, "Ada", &data));
            fake.until(running, "the command's output", |log| {
                sent(log, "Command output") == 1
            })?;
            super::script::settle(running)
        });
        Ran {
            effects: effects.unwrap_or_else(|e| panic!("{e}")),
            // With what the stop sends: the poll that confirms the last update.
            frames: chat::frames(&fake.log(), "\"method\":\"getUpdates\""),
        }
    });
}
