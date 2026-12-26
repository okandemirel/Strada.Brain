//! The connection to the gateway: what `discord.js` makes of each dispatch, and what
//! `@discordjs/ws` does when a connection ends.

use std::cell::{Cell, RefCell};
use std::error::Error as _;
use std::future::{Future as _, IntoFuture as _, poll_fn};
use std::io::ErrorKind;
use std::pin::Pin;
use std::rc::Rc;
use std::task::Poll;

use futures_util::StreamExt as _;
use sb_contracts::AppError;
use sb_js::json::{Value, parse};
use sb_rt::{Sleep, Task, Thrown, date_now, detach, set_immediate, set_timeout, sleep};
use tokio_websockets::{Error as SocketError, upgrade::Error as UpgradeError};
use twilight_gateway::error::{ReceiveMessageError, ReceiveMessageErrorType};
use twilight_gateway::{CloseFrame, ConfigBuilder, Intents, Message, MessageSender, ShardState};
use twilight_gateway::{Session as Resumed, Shard, ShardId};

use super::raw::{list, number, text};
use super::{Shared, objects};
use crate::channels::discord::bot::client::ClientEvent;

/// `waitGuildTimeout`: how long ready waits for the next guild.
const GUILD_WAIT_MS: f64 = 15_000.0;
/// `readyTimeout`: how long an identify waits for its `READY`.
const READY_WAIT_MS: f64 = 15_000.0;
/// The time between two identifies.
const IDENTIFY_MS: f64 = 5000.0;
/// How long a connection that ended waits before the next.
const RECONNECT_MS: f64 = 500.0;
/// How long `ws` waits for the other side to close.
const CLOSE_WAIT_MS: f64 = 30_000.0;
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

/// `sessionInfo`.
#[derive(Clone)]
pub(super) struct Session {
    id: String,
    sequence: f64,
    resume_url: Option<String>,
}

/// What comes after a connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Resume,
    /// Told to resume: the original does so on the same connection.
    ResumeInSilence,
    /// A new session.
    Identify,
    /// The connection that waits for its `READY` is given up without a word of it.
    IdentifyInSilence,
    Stop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Between two connections, or after the last.
    Idle,
    Connecting,
    /// Identified, with no `READY` yet.
    Identifying,
    Open,
}

/// The connections of one login.
pub(super) struct Run {
    token: String,
    url: String,
    logged_in: Task<Result<(), AppError>>,
    /// Connected, with the login not told yet.
    connected: Cell<bool>,
    phase: Cell<Phase>,
    /// Set when this side closes: what to do once the other side has closed too.
    closing: Cell<Option<Next>>,
    /// Whether the connection takes the place of one the original keeps.
    in_silence: Cell<bool>,
    sender: RefCell<Option<MessageSender>>,
    /// Settled to drop the connection as it is.
    dropped: Task<()>,
    /// Settled when a connection that was told to stop has closed.
    stopped: Task<()>,
}

impl Run {
    pub(super) fn new(token: &str, url: String, logged_in: Task<Result<(), AppError>>) -> Self {
        Self {
            token: token.to_owned(),
            url,
            logged_in,
            connected: Cell::new(false),
            phase: Cell::new(Phase::Idle),
            closing: Cell::new(None),
            in_silence: Cell::new(false),
            sender: RefCell::default(),
            dropped: Task::pending(),
            stopped: Task::pending(),
        }
    }

    /// The login goes on once all that one read brought is taken: a guild that comes with `READY`
    /// is known by then.
    fn tell_login(&self) {
        if self.connected.take() {
            self.logged_in.settle(Ok(()));
        }
    }

    /// Asks for the connection to be closed. A connection that is gone has nothing to close.
    fn close(&self, next: Next) {
        self.closing.set(Some(next));
        if let Some(sender) = &*self.sender.borrow() {
            let _ = sender.close(CloseFrame::NORMAL);
        }
    }
}

/// `shard.destroy()` of `@discordjs/ws`.
pub(super) async fn stop(shared: &Shared, run: &Run) {
    match run.phase.get() {
        // Not taken back: a shard that waits to connect again still does.
        Phase::Idle => return,
        Phase::Connecting => run.dropped.settle(()),
        // The wait for `READY` ends too, and connects again; the first close is never told.
        Phase::Identifying => {
            shared.session.take();
            run.close(Next::IdentifyInSilence);
            return Task::pending().await;
        }
        Phase::Open => {
            run.close(Next::Stop);
            let dropped = run.dropped.clone();
            let give_up = set_timeout(CLOSE_WAIT_MS, move || dropped.settle(()));
            run.stopped.clone().await;
            give_up.clear();
        }
    }
    shared.session.take();
}

pub(super) async fn run(shared: Rc<Shared>, run: Rc<Run>) -> Result<(), Thrown> {
    let mut shard = connect(&shared, &run);
    let mut dropped = Box::pin(run.dropped.clone().into_future());
    let mut late: Option<Pin<Box<Sleep>>> = None;
    loop {
        let item = poll_fn(|cx| {
            if dropped.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Got::Dropped);
            }
            if late
                .as_mut()
                .is_some_and(|l| l.as_mut().poll(cx).is_ready())
            {
                return Poll::Ready(Got::Late);
            }
            let item = shard.poll_next_unpin(cx).map(Got::Item);
            if item.is_pending() {
                run.tell_login();
            }
            // A connection that ends without a close is not told: the shard is already on the
            // next one.
            let connected = matches!(run.phase.get(), Phase::Identifying | Phase::Open);
            let lost = matches!(shard.state(), ShardState::Disconnected { .. });
            if item.is_pending() && connected && lost && run.closing.get().is_none() {
                return Poll::Ready(Got::Lost);
            }
            item
        });
        let item = item.await;
        if let Some(latency) = shard.latency().recent().first() {
            shared.ping.set(latency.as_millis() as f64);
        }
        let gone = !matches!(item, Got::Item(Some(Ok(Message::Close(_)))));
        let next = match item {
            Got::Dropped => {
                if run.closing.get() == Some(Next::Stop) {
                    shared.emit(ClientEvent::ShardReconnecting { shard_id: 0.0 });
                }
                break;
            }
            Got::Late if run.closing.get().is_none() => {
                shared.session.take();
                run.close(Next::Identify);
                late = Some(Box::pin(sleep(CLOSE_WAIT_MS)));
                continue;
            }
            Got::Late | Got::Lost => ended(&shared, &run, 1006),
            Got::Item(Some(Ok(Message::Text(json)))) => {
                if run.closing.get().is_none() {
                    take(&shared, &run, &json, &mut late);
                    continue;
                }
                // What still comes is not heard, but a hello is of the next connection.
                if !hello(&json) {
                    continue;
                }
                ended(&shared, &run, 1006)
            }
            Got::Item(Some(Ok(Message::Close(frame)))) => {
                ended(&shared, &run, frame.map_or(1005, |f| f.code))
            }
            Got::Item(Some(Err(error))) => match error.kind() {
                ReceiveMessageErrorType::Reconnect => refused(&shared, &run, &error),
                _ => continue,
            },
            Got::Item(None) => break,
        };
        run.phase.set(Phase::Idle);
        late = None;
        // The answer to a close of the other side goes out with the next poll.
        let told = run.closing.take().is_some();
        if next == Next::Stop {
            if !told {
                let _ = shard.next().await;
            }
            break;
        }
        run.in_silence.set(next == Next::ResumeInSilence);
        if next != Next::ResumeInSilence {
            sleep(RECONNECT_MS).await;
        }
        // The shard goes on by itself with the session it has. Where that is not the session the
        // original goes on with, another shard takes its place.
        let resumes = shared.session.borrow().is_some();
        if !gone && shard.session().is_some() == resumes {
            run.phase.set(Phase::Connecting);
            continue;
        }
        if !gone && !told {
            let _ = poll_fn(|cx| Poll::Ready(shard.poll_next_unpin(cx).is_ready())).await;
        }
        shard = connect(&shared, &run);
    }
    run.phase.set(Phase::Idle);
    run.stopped.settle(());
    Ok(())
}

enum Got {
    Item(Option<Result<Message, ReceiveMessageError>>),
    /// The connection ended without a close.
    Lost,
    /// The time to wait for something is over.
    Late,
    Dropped,
}

fn connect(shared: &Shared, run: &Run) -> Shard {
    let intents = Intents::from_bits_truncate(shared.options.intents);
    let queue = shared.queue.borrow_mut().get_or_insert_default().clone();
    let mut config = ConfigBuilder::new(run.token.clone(), intents)
        .queue(queue)
        .proxy_url(run.url.clone());
    if let Some(session) = &*shared.session.borrow() {
        config = config.session(Resumed::new(session.sequence as u64, session.id.clone()));
        if let Some(url) = &session.resume_url {
            config = config.resume_url(url.clone());
        }
    }
    let shard = Shard::with_config(ShardId::ONE, config.build());
    run.sender.replace(Some(shard.sender()));
    run.phase.set(Phase::Connecting);
    shard
}

/// The connection closed.
fn ended(shared: &Shared, run: &Run, code: u16) -> Next {
    run.tell_login();
    // The shard waits for no guild until it has connected again; its timer runs on.
    shared.awaited_guilds.take();
    let closing = run.closing.get();
    if matches!(
        closing,
        Some(Next::IdentifyInSilence | Next::ResumeInSilence)
    ) {
        return closing.unwrap_or(Next::Resume);
    }
    if closing.is_none()
        && let Some(message) = fatal(code)
    {
        shared.emit(ClientEvent::ShardDisconnect {
            code: Some(f64::from(code)),
            shard_id: 0.0,
        });
        shared.session.take();
        run.logged_in.settle(Err(AppError::new(message)));
        return Next::Stop;
    }
    shared.emit(ClientEvent::ShardReconnecting { shard_id: 0.0 });
    let next = closing.unwrap_or(match code {
        1000 | 4003 | 4005 | 4007 | 4008 => Next::Identify,
        _ => Next::Resume,
    });
    if next == Next::Identify {
        shared.session.take();
    }
    next
}

/// The connection was not made.
fn refused(shared: &Shared, run: &Run, error: &ReceiveMessageError) -> Next {
    shared.emit(ClientEvent::ShardReconnecting { shard_id: 0.0 });
    let source = error.source();
    let socket = source.and_then(|s| s.downcast_ref::<SocketError>());
    let message = match socket {
        // `KnownNetworkErrorCodes`.
        Some(SocketError::Io(error))
            if [
                ErrorKind::ConnectionRefused,
                ErrorKind::ConnectionReset,
                ErrorKind::TimedOut,
            ]
            .contains(&error.kind()) =>
        {
            shared.session.take();
            return Next::Identify;
        }
        Some(SocketError::Upgrade(UpgradeError::DidNotSwitchProtocols(status))) => {
            format!("Unexpected server response: {status}")
        }
        Some(error) => error.to_string(),
        None => "Opening handshake has timed out".to_owned(),
    };
    run.logged_in.settle(Err(AppError::new(message)));
    Next::Resume
}

fn hello(json: &str) -> bool {
    parse(json).is_ok_and(|frame| number(&frame, "op") == Some(10.0))
}

fn take(shared: &Rc<Shared>, run: &Run, json: &str, late: &mut Option<Pin<Box<Sleep>>>) {
    let Ok(frame) = parse(json) else {
        return;
    };
    match number(&frame, "op") {
        Some(0.0) => dispatched(shared, run, &frame, late),
        Some(10.0) => {
            if let Some(session) = &*shared.session.borrow() {
                // The original gets no hello where it resumes on the same connection.
                if !run.in_silence.take() {
                    shared.sequence_at_hello.set(session.sequence);
                }
                run.phase.set(Phase::Open);
                return;
            }
            run.phase.set(Phase::Identifying);
            let at = shared.next_identify.get().max(date_now());
            shared.next_identify.set(at + IDENTIFY_MS);
            let wait = at - date_now() + READY_WAIT_MS;
            *late = Some(Box::pin(sleep(wait)));
        }
        // The shard closes the connection by itself.
        Some(7.0) => {
            run.closing.set(Some(Next::Resume));
            *late = Some(Box::pin(sleep(CLOSE_WAIT_MS)));
        }
        Some(9.0) => {
            let resumes = frame.get("d").and_then(Value::as_bool) == Some(true)
                && shared.session.borrow().is_some();
            run.closing.set(Some(if resumes {
                Next::ResumeInSilence
            } else {
                Next::Identify
            }));
            *late = Some(Box::pin(sleep(CLOSE_WAIT_MS)));
        }
        _ => {}
    }
}

fn dispatched(shared: &Rc<Shared>, run: &Run, frame: &Value, late: &mut Option<Pin<Box<Sleep>>>) {
    let (Some(name), Some(data)) = (text(frame, "t"), frame.get("d")) else {
        return;
    };
    let sequence = number(frame, "s").unwrap_or_default();
    if name == "READY" {
        shared.session.replace(Some(Session {
            id: text(data, "session_id").unwrap_or_default(),
            sequence,
            resume_url: text(data, "resume_gateway_url"),
        }));
    }
    if let Some(session) = &mut *shared.session.borrow_mut() {
        session.sequence = session.sequence.max(sequence);
    }
    match name.as_str() {
        "READY" => {
            run.phase.set(Phase::Open);
            *late = None;
            ready_packet(shared, data);
            run.connected.set(true);
            wait_for_guilds(shared);
        }
        "RESUMED" => {
            let now = shared.session.borrow().as_ref().map(|s| s.sequence);
            shared.emit(ClientEvent::ShardResume {
                shard_id: 0.0,
                replayed_events: now.unwrap_or_default() - shared.sequence_at_hello.get(),
            });
            run.connected.set(true);
        }
        _ if hold(shared, &name, data) => {}
        _ => {
            dispatch(shared, &name, data);
            if ["GUILD_CREATE", "GUILD_DELETE"].contains(&name.as_str()) {
                got_guild(shared, text(data, "id"));
            }
        }
    }
}

/// Puts a dispatch aside that is not taken before the client is ready.
fn hold(shared: &Shared, name: &str, data: &Value) -> bool {
    let holds = !shared.ready.get() && !BEFORE_READY.contains(&name);
    if holds {
        let held = (name.to_owned(), data.clone());
        shared.held.borrow_mut().push_back(held);
    }
    holds
}

/// `client.user` and the guilds, from `READY`.
fn ready_packet(shared: &Shared, data: &Value) {
    let mut cache = shared.cache.borrow_mut();
    if let Some(user) = data.get("user")
        && let Some(id) = text(user, "id")
    {
        cache.put_user(user);
        shared.user_id.replace(Some(id));
    }
    let guilds = list(data, "guilds");
    for guild in guilds {
        cache.put_guild(guild);
    }
    let awaited = guilds.iter().filter_map(|g| text(g, "id")).collect();
    shared.awaited_guilds.replace(Some(awaited));
}

fn got_guild(shared: &Rc<Shared>, id: Option<String>) {
    if let Some(awaited) = &mut *shared.awaited_guilds.borrow_mut() {
        awaited.retain(|g| Some(g) != id.as_ref());
    } else {
        return;
    }
    wait_for_guilds(shared);
}

/// Ready once every guild has come, or none has for a while.
fn wait_for_guilds(shared: &Rc<Shared>) {
    let timer = shared.guild_timer.take();
    if let Some(timer) = timer {
        timer.clear();
    }
    let waiting = shared.awaited_guilds.borrow().as_ref().map(Vec::len);
    if waiting == Some(0) {
        ready(shared);
        return;
    }
    let weak = Rc::downgrade(shared);
    let timer = set_timeout(GUILD_WAIT_MS, move || {
        if let Some(shared) = weak.upgrade() {
            ready(&shared);
        }
    });
    shared.guild_timer.replace(Some(timer));
}

/// The shard is ready; with the first time the client is.
fn ready(shared: &Rc<Shared>) {
    shared.awaited_guilds.take();
    if shared.ready.replace(true) {
        return;
    }
    shared.emit(ClientEvent::Ready);
    let shared = shared.clone();
    detach("discord held packets", async move {
        loop {
            let held = shared.held.borrow_mut().pop_front();
            let Some((name, data)) = held else {
                return Ok(());
            };
            set_immediate().await;
            dispatch(&shared, &name, &data);
        }
    });
}

fn dispatch(shared: &Rc<Shared>, name: &str, data: &Value) {
    let event = match name {
        "MESSAGE_CREATE" => objects::message(shared, data),
        "INTERACTION_CREATE" => objects::interaction(shared, data),
        "MESSAGE_REACTION_ADD" => objects::reaction(shared, data),
        _ => {
            shared.cache.borrow_mut().apply(name, data);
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
