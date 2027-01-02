//! Slack's socket mode against the fake: a message and its answer, a file, a refused user, a
//! dropped connection, a command's approval buttons.

use sb_js::json::Value;

use super::chat::{self, Fake};
use super::run::{self, Ran};
use super::world;

fn envelope(id: u32, kind: &str, payload: &str) -> String {
    format!(
        r#"{{"do":"slack","envelope":{{"type":"{kind}","envelope_id":"e{id}","accepts_response_payload":false,"payload":{payload}}}}}"#
    )
}

fn message(id: u32, user: &str, text: &str, more: &str) -> String {
    let payload = format!(
        r#"{{"type":"event_callback","team_id":"T1","api_app_id":"A1","event_id":"Ev{id}","event_time":1767225600,"authorizations":[{{"team_id":"T1","user_id":"U000BOT","is_bot":true}}],"event":{{"type":"message","channel":"D100","channel_type":"im","team":"T1","user":"{user}","text":"{text}","ts":"1767225{id}.000100"{more}}}}}"#
    );
    envelope(id, "events_api", &payload)
}

fn press(id: u32, user: &str, action: &str) -> String {
    let payload = format!(
        r#"{{"type":"block_actions","api_app_id":"A1","team":{{"id":"T1"}},"user":{{"id":"{user}","team_id":"T1"}},"channel":{{"id":"D100"}},"trigger_id":"t{id}","message":{{"ts":"1767225600.000900"}},"container":{{"type":"message","channel_id":"D100"}},"actions":[{{"type":"button","action_id":"{action}","block_id":"b","action_ts":"1767225{id}.000100"}}]}}"#
    );
    envelope(id, "interactive", &payload)
}

/// Messages the daemon wrote that hold `part`.
fn sent(log: &[String], part: &str) -> usize {
    log.iter()
        .filter(|l| l.contains("\"method\":\"chat.") && l.contains(part))
        .count()
}

fn count(log: &[String], part: &str) -> usize {
    log.iter().filter(|l| l.contains(part)).count()
}

/// The first button of the question the daemon asked. The blocks are a string in the log.
fn button(log: &[String]) -> String {
    let line = log
        .iter()
        .find(|l| l.contains("action_id"))
        .expect("the question");
    let from = line.split_once("action_id").expect("a button").1;
    let start = from.find("confirm_").expect("an id");
    from.get(start..)
        .expect("an id")
        .split(['\\', '"'])
        .next()
        .expect("an id")
        .to_owned()
}

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("slack").with_sink(answers).unwrap();
    let web = world::free_port();
    let bot = ["xo", "xb-invented-token-of-no-one"].concat();
    let app = ["xa", "pp-invented-token-of-no-one"].concat();
    let fake = Fake::start();
    let port = fake.port.to_string();
    let fence = format!("{web},{port}");
    let mut input = world::input(
        &bench,
        web,
        &[
            ("SLACK_BOT_TOKEN", &bot),
            ("SLACK_APP_TOKEN", &app),
            ("SLACK_SIGNING_SECRET", "invented-signing-secret"),
            ("SLACK_SOCKET_MODE", "true"),
            ("ALLOWED_SLACK_WORKSPACES", "T1"),
            ("ALLOWED_SLACK_USER_IDS", "U111"),
            ("SB_FAKE_CHAT", &port),
            ("SB_FENCE_LOCAL", &fence),
            // The original sends what is not on this list to the proxy of the environment.
            ("NO_PROXY", "127.0.0.1,localhost,slack.com,files.slack.com"),
        ],
    );
    input.args = ["start", "--channel", "slack"].map(str::to_owned).to_vec();
    let places = [(port.clone(), "<chat>")];
    run::compare(&bench, web, "slack", &run::not_web(), &places, |side| {
        // The original's proxy agent takes no `ws:` address; the port has no redirection.
        fake.tell(if chat::is_original(&side) {
            r#"{"do":"reset","socket":"wss://wss-primary.slack.com/slack"}"#
        } else {
            r#"{"do":"reset"}"#
        });
        let mut frames = Vec::new();
        let effects = bench.drive(&chat::redirected(side), &input, |running| {
                fake.until(running, "the connection", |log| {
                    count(log, "apps.connections.open") == 1
                })?;
                super::script::settle(running)?;
                fake.tell(&message(201, "U111", "What does this project hold?", ""));
                fake.until(running, "the answer", |log| sent(log, "Recorded reply.") == 1)?;
                super::script::settle(running)?;
                fake.tell(
                    r#"{"do":"file","path":"/files-pri/T1-F1/notes.txt","content":"invented notes\n"}"#,
                );
                fake.tell(&message(
                    202,
                    "U111",
                    "Read this file.",
                    r#","subtype":"file_share","files":[{"id":"F1","name":"notes.txt","mimetype":"text/plain","size":15,"url_private":"https://files.slack.com/files-pri/T1-F1/notes.txt"}]"#,
                ));
                fake.until(running, "the file's answer", |log| {
                    sent(log, "Recorded reply.") == 2
                })?;
                super::script::settle(running)?;
                fake.tell(&message(203, "U999", "Let me in.", ""));
                fake.until(running, "the refusal", |log| sent(log, "not authorized") == 1)?;
                super::script::settle(running)?;
                let dropped = fake.tell(r#"{"do":"drop"}"#);
                assert!(
                    dropped.get("dropped").and_then(Value::as_number) >= Some(1.0),
                    "no socket to drop"
                );
                fake.until(running, "the new connection", |log| {
                    count(log, "apps.connections.open") == 2
                })?;
                super::script::settle(running)?;
                fake.tell(&message(204, "U111", "Are you still there?", ""));
                fake.until(running, "the answer after the drop", |log| {
                    sent(log, "Recorded reply.") == 3
                })?;
                super::script::settle(running)?;
                fake.tell(&message(205, "U111", " /run echo invented", ""));
                fake.until(running, "the question", |log| sent(log, "action_id") == 1)?;
                super::script::settle(running)?;
                let button = button(&fake.log());
                fake.tell(&press(206, "U999", &button));
                fake.until(running, "the refused press", |log| {
                    sent(log, "not authorized") == 2
                })?;
                fake.tell(&press(207, "U111", &button));
                fake.until(running, "the command's output", |log| {
                    sent(log, "Command output") == 1
                })?;
                super::script::settle(running)?;
                frames = chat::frames(&fake.log(), "no poll");
                Ok(())
            });
        Ran {
            effects: effects.unwrap_or_else(|e| panic!("{e}")),
            frames,
        }
    });
}
