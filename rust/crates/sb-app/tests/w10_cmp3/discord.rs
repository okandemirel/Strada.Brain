//! Discord against the fake: a message and its answer, a file, a refused user, a dropped
//! connection, a command's approval buttons.

use sb_js::json::Value;

use super::chat::{self, Fake};
use super::run::{self, Ran};
use super::world;

const ADA: &str = r#"{"id":"111","username":"ada","discriminator":"0","avatar":null}"#;
const EVE: &str = r#"{"id":"999","username":"eve","discriminator":"0","avatar":null}"#;

fn member(user: &str) -> String {
    format!(
        r#"{{"user":{user},"roles":[],"joined_at":"2026-01-01T00:00:00+00:00","deaf":false,"mute":false,"flags":0,"permissions":"0"}}"#
    )
}

fn message(id: u32, user: &str, content: &str, attachments: &str) -> String {
    let member = member(user);
    format!(
        r#"{{"do":"dispatch","t":"MESSAGE_CREATE","d":{{"id":"{id}","channel_id":"100","guild_id":"900","author":{user},"member":{member},"content":"{content}","attachments":[{attachments}],"embeds":[],"mentions":[],"mention_roles":[],"mention_everyone":false,"pinned":false,"tts":false,"type":0,"edited_timestamp":null,"timestamp":"2026-01-01T00:00:00+00:00"}}}}"#
    )
}

fn press(id: u32, user: &str, custom: &str) -> String {
    let member = member(user);
    format!(
        r#"{{"do":"dispatch","t":"INTERACTION_CREATE","d":{{"id":"{id}","application_id":"1000","type":3,"token":"press{id}","version":1,"channel_id":"100","guild_id":"900","channel":{{"id":"100","type":0}},"member":{member},"data":{{"custom_id":"{custom}","component_type":2}},"message":{{"id":"7999","channel_id":"100","content":"","author":{{"id":"1000","username":"brain","discriminator":"0","avatar":null,"bot":true}},"attachments":[],"embeds":[],"mentions":[],"mention_roles":[],"mention_everyone":false,"pinned":false,"tts":false,"type":0,"edited_timestamp":null,"timestamp":"2026-01-01T00:00:00+00:00"}},"app_permissions":"0","locale":"en-US","entitlements":[],"authorizing_integration_owners":{{}}}}}}"#
    )
}

/// Messages the daemon wrote into the channel that hold `part`.
fn sent(log: &[String], part: &str) -> usize {
    log.iter()
        .filter(|l| {
            l.contains("\"path\":\"/channels/100/messages")
                && !l.contains("\"method\":\"GET\"")
                && l.contains(part)
        })
        .count()
}

fn count(log: &[String], part: &str) -> usize {
    log.iter().filter(|l| l.contains(part)).count()
}

/// The first button of the question the daemon asked.
fn button(log: &[String]) -> String {
    log.iter()
        .find_map(|l| l.split_once(r#""custom_id":""#))
        .and_then(|(_, rest)| rest.split_once('"'))
        .expect("a button")
        .0
        .to_owned()
}

pub fn script() {
    let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
    let bench = run::bench("discord").with_sink(answers).unwrap();
    let web = world::free_port();
    let token = ["aW52ZW50ZWQ", ".invented.token-of-no-one"].concat();
    let fake = Fake::start();
    let port = fake.port.to_string();
    let fence = format!("{web},{port}");
    let mut input = world::input(
        &bench,
        web,
        &[
            ("DISCORD_BOT_TOKEN", &token),
            ("ALLOWED_DISCORD_USER_IDS", "111"),
            ("SB_FAKE_CHAT", &port),
            ("SB_FENCE_LOCAL", &fence),
            // The original sends what is not on this list to the proxy of the environment.
            (
                "NO_PROXY",
                "127.0.0.1,localhost,discord.com,cdn.discordapp.com",
            ),
        ],
    );
    input.args = ["start", "--channel", "discord"]
        .map(str::to_owned)
        .to_vec();
    let places = [(port.clone(), "<chat>")];
    run::compare(&bench, web, "discord", &run::not_web(), &places, |side| {
        fake.tell(r#"{"do":"reset"}"#);
        let mut frames = Vec::new();
        let effects = bench.drive(&chat::redirected(side), &input, |running| {
                fake.until(running, "the login", |log| {
                    count(log, "\"method\":\"identify\"") == 1
                })?;
                super::script::settle(running)?;
                fake.tell(&message(2001, ADA, "What does this project hold?", ""));
                fake.until(running, "the answer", |log| sent(log, "Recorded reply.") == 1)?;
                super::script::settle(running)?;
                fake.tell(
                    r#"{"do":"file","path":"/attachments/100/555/notes.txt","content":"invented notes\n"}"#,
                );
                fake.tell(&message(
                    2002,
                    ADA,
                    "Read this file.",
                    r#"{"id":"555","filename":"notes.txt","size":15,"content_type":"text/plain","url":"https://cdn.discordapp.com/attachments/100/555/notes.txt","proxy_url":"https://cdn.discordapp.com/attachments/100/555/notes.txt"}"#,
                ));
                fake.until(running, "the file's answer", |log| {
                    sent(log, "Recorded reply.") == 2
                })?;
                super::script::settle(running)?;
                fake.tell(&message(2003, EVE, "Let me in.", ""));
                fake.until(running, "the refusal", |log| sent(log, "not authorized") == 1)?;
                super::script::settle(running)?;
                let dropped = fake.tell(r#"{"do":"drop"}"#);
                assert!(
                    dropped.get("dropped").and_then(Value::as_number) >= Some(1.0),
                    "no socket to drop"
                );
                fake.until(running, "the resume", |log| {
                    count(log, "\"method\":\"resume\"") == 1
                })?;
                super::script::settle(running)?;
                fake.tell(&message(2004, ADA, "Are you still there?", ""));
                fake.until(running, "the answer after the drop", |log| {
                    sent(log, "Recorded reply.") == 3
                })?;
                super::script::settle(running)?;
                // A message that starts with a slash is not read; the command is found after
                // the space is trimmed.
                fake.tell(&message(2005, ADA, " /run echo invented", ""));
                fake.until(running, "the question", |log| sent(log, "custom_id") == 1)?;
                super::script::settle(running)?;
                let button = button(&fake.log());
                fake.tell(&press(8001, EVE, &button));
                fake.until(running, "the refused press", |log| {
                    count(log, "Unauthorized") == 1
                })?;
                fake.tell(&press(8002, ADA, &button));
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
