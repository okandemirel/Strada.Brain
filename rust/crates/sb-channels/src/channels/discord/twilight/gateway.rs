//! The shard's frames: what `discord.js` makes of each dispatch and of a close.

use std::rc::Rc;

use futures_util::StreamExt as _;
use sb_contracts::AppError;
use sb_js::json::{Value, parse};
use sb_rt::{Task, Thrown, date_now, set_timeout};
use twilight_gateway::{Message, Shard};

use super::raw::{flag, list, number, text};
use super::{ClientUser, INVALID_TOKEN, Shared, objects};
use crate::channels::discord::bot::client::ClientEvent;

/// `waitGuildTimeout`: how long ready waits for the next guild.
const GUILD_WAIT_MS: f64 = 15_000.0;
/// The dispatches `discord.js` takes before it is ready.
const BEFORE_READY: [&str; 7] = [
    "READY",
    "RESUMED",
    "GUILD_CREATE",
    "GUILD_DELETE",
    "GUILD_MEMBERS_CHUNK",
    "GUILD_MEMBER_ADD",
    "GUILD_MEMBER_REMOVE",
];

/// What `@discordjs/ws` says of a close it does not come back from.
fn fatal(code: u16) -> Option<&'static str> {
    Some(match code {
        4004 => "Authentication failed",
        4010 => "Invalid shard",
        4011 => "Sharding is required",
        4012 => "Used an invalid API version",
        4013 => "Used invalid intents",
        4014 => "Used disallowed intents",
        _ => return None,
    })
}

/// Where the sequence stands, for the count of replayed events.
#[derive(Default)]
struct Sequence {
    last: f64,
    at_close: f64,
}

pub(super) async fn run(
    shared: Rc<Shared>,
    mut shard: Shard,
    logged_in: Task<Result<(), AppError>>,
    closed: Task<()>,
) -> Result<(), Thrown> {
    let mut sequence = Sequence::default();
    while let Some(item) = shard.next().await {
        if let Some(latency) = shard.latency().recent().first() {
            shared.ping.set(latency.as_millis() as f64);
        }
        match item {
            Ok(Message::Text(json)) => {
                if shared.destroyed.get() {
                    continue;
                }
                let Ok(frame) = parse(&json) else {
                    continue;
                };
                if number(&frame, "op") != Some(0.0) {
                    continue;
                }
                if let Some(s) = number(&frame, "s") {
                    sequence.last = s;
                }
                let (Some(name), Some(data)) = (text(&frame, "t"), frame.get("d")) else {
                    continue;
                };
                if name == "RESUMED" {
                    shared.emit(ClientEvent::ShardResume {
                        shard_id: 0.0,
                        replayed_events: sequence.last - sequence.at_close,
                    });
                    continue;
                }
                handle(&shared, &name, data.clone(), &logged_in);
            }
            Ok(Message::Close(frame)) => {
                if shared.destroyed.get() {
                    break;
                }
                let code = frame.map(|f| f.code);
                sequence.at_close = sequence.last;
                let Some(message) = code.and_then(fatal) else {
                    shared.emit(ClientEvent::ShardReconnecting { shard_id: 0.0 });
                    continue;
                };
                shared.ready.set(false);
                shared.emit(ClientEvent::ShardDisconnect {
                    code: code.map(f64::from),
                    shard_id: 0.0,
                });
                let message = if code == Some(4004) {
                    INVALID_TOKEN
                } else {
                    message
                };
                logged_in.settle(Err(AppError::new(message)));
                break;
            }
            // The shard connects again by itself.
            Err(_) => {
                if shared.destroyed.get() {
                    break;
                }
            }
        }
    }
    closed.settle(());
    Ok(())
}

fn handle(shared: &Rc<Shared>, name: &str, data: Value, logged_in: &Task<Result<(), AppError>>) {
    if !shared.ready.get() && !BEFORE_READY.contains(&name) {
        let held = (name.to_owned(), data);
        shared.session.borrow_mut().held.push_back(held);
        return;
    }
    match name {
        "READY" => {
            ready_packet(shared, &data);
            logged_in.settle(Ok(()));
            wait_for_guilds(shared);
        }
        "GUILD_CREATE" | "GUILD_DELETE" if !shared.ready.get() => {
            {
                let mut session = shared.session.borrow_mut();
                session.cache.apply(name, &data);
                let id = text(&data, "id");
                session.awaited_guilds.retain(|g| Some(g) != id.as_ref());
            }
            wait_for_guilds(shared);
        }
        _ => dispatch(shared, name, &data),
    }
}

/// `client.user` and the application, from `READY`.
fn ready_packet(shared: &Shared, data: &Value) {
    let mut session = shared.session.borrow_mut();
    if let Some(user) = data.get("user")
        && let Some(id) = text(user, "id")
    {
        session.cache.put_user(&id);
        // `User#tag`.
        let tag = text(user, "username").map(|name| match text(user, "discriminator").as_deref() {
            Some("0" | "0000") | None => name,
            Some(discriminator) => format!("{name}#{discriminator}"),
        });
        session.user = Some(ClientUser { id, tag });
    }
    session.application_id = data.get("application").and_then(|a| text(a, "id"));
    session.awaited_guilds = list(data, "guilds")
        .iter()
        .filter(|g| flag(g, "unavailable"))
        .filter_map(|g| text(g, "id"))
        .collect();
}

/// Ready once every guild has come, or none has for a while.
fn wait_for_guilds(shared: &Rc<Shared>) {
    if shared.ready.get() {
        return;
    }
    let (timer, waiting) = {
        let mut session = shared.session.borrow_mut();
        (
            session.guild_timer.take(),
            !session.awaited_guilds.is_empty(),
        )
    };
    if let Some(timer) = timer {
        timer.clear();
    }
    if !waiting {
        ready(shared);
        return;
    }
    let weak = Rc::downgrade(shared);
    let timer = set_timeout(GUILD_WAIT_MS, move || {
        if let Some(shared) = weak.upgrade() {
            ready(&shared);
        }
    });
    shared.session.borrow_mut().guild_timer = Some(timer);
}

fn ready(shared: &Rc<Shared>) {
    shared.ready.set(true);
    shared.emit(ClientEvent::Ready);
    loop {
        let held = shared.session.borrow_mut().held.pop_front();
        let Some((name, data)) = held else {
            break;
        };
        dispatch(shared, &name, &data);
    }
}

fn dispatch(shared: &Rc<Shared>, name: &str, data: &Value) {
    let event = match name {
        "MESSAGE_CREATE" => objects::message(shared, data),
        "INTERACTION_CREATE" => objects::interaction(shared, data),
        "MESSAGE_REACTION_ADD" => objects::reaction(shared, data),
        _ => {
            shared.session.borrow_mut().cache.apply(name, data);
            None
        }
    };
    if let Some(event) = event {
        shared.emit(event);
    }
}

/// `createdTimestamp` of a snowflake.
pub(super) fn created_at(id: &str) -> f64 {
    match id.parse::<u64>() {
        Ok(id) => ((id >> 22) + 1_420_070_400_000) as f64,
        Err(_) => date_now(),
    }
}
