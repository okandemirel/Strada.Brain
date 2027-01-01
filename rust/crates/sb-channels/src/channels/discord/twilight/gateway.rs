//! The connection to the gateway, as `@discordjs/ws` keeps it, and what `discord.js` makes of each
//! dispatch.

use std::cell::{Cell, RefCell};
use std::future::{Future, IntoFuture as _, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use futures_util::{SinkExt as _, StreamExt as _};
use sb_contracts::AppError;
use sb_js::json::{Value, parse, stringify};
use sb_rt::{Sleep, Task, Thrown, date_now, detach, set_immediate, set_timeout, sleep};

use super::raw::{list, number, object, string, text};
use super::socket::{self, ConnectError, Message, Socket, SocketError};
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
/// `handshakeTimeout`.
const HANDSHAKE_WAIT_MS: f64 = 30_000.0;
/// `large_threshold` of `discord.js`.
const LARGE_THRESHOLD: f64 = 50.0;
/// What the identify says of the library.
const LIBRARY: &str = "@discordjs/ws 1.2.3";
/// `CloseCodes.Resuming` of `@discordjs/ws`.
const RESUMING: u16 = 4200;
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
    /// A new session.
    Identify,
    /// The connection that waits for its hello or its `READY` is given up without a word of it.
    IdentifyInSilence,
    Stop,
}

impl Next {
    /// The code this side closes with: `Resuming` where the session is kept, else `Normal`.
    fn close_code(self) -> u16 {
        match self {
            Next::Resume => RESUMING,
            _ => 1000,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Between two connections, or after the last.
    Idle,
    Connecting,
    /// Connected, with no hello yet, or identified with no `READY` yet.
    Identifying,
    Open,
}

/// `helloTimeout`: how long a connection waits for its hello.
pub const HELLO_WAIT_MS: f64 = 60_000.0;

thread_local! {
    static HELLO_WAIT: Cell<f64> = const { Cell::new(HELLO_WAIT_MS) };
}

/// A shorter wait, for a test that plays in real time.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_hello_wait(ms: f64) {
    HELLO_WAIT.set(ms);
}

/// The connections of one login.
pub(super) struct Run {
    token: String,
    url: String,
    logged_in: Task<Result<(), AppError>>,
    phase: Cell<Phase>,
    /// Set when this side closes: what to do once the other side has closed too.
    closing: Cell<Option<Next>>,
    /// Settled when `closing` is set from outside the connection.
    asked: RefCell<Task<()>>,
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
            phase: Cell::new(Phase::Idle),
            closing: Cell::new(None),
            asked: RefCell::new(Task::pending()),
            dropped: Task::pending(),
            stopped: Task::pending(),
        }
    }

    /// Asks for the connection to be closed.
    fn close(&self, next: Next) {
        self.closing.set(Some(next));
        self.asked.borrow().settle(());
    }
}

/// `shard.destroy()` of `@discordjs/ws`.
pub(super) async fn stop(shared: &Shared, run: &Run) {
    match run.phase.get() {
        // Not taken back: a shard that waits to connect again still does.
        Phase::Idle => return,
        Phase::Connecting => run.dropped.settle(()),
        // The wait for hello or `READY` ends too, and connects again; the first close is never
        // told.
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
    let mut dropped = Box::pin(run.dropped.clone().into_future());
    loop {
        let next = connection(&shared, &run, &mut dropped).await;
        run.phase.set(Phase::Idle);
        run.closing.take();
        match next {
            Some(Next::Stop) | None => break,
            Some(_) => sleep(RECONNECT_MS).await,
        }
    }
    run.stopped.settle(());
    Ok(())
}

type Timer = Option<Pin<Box<Sleep>>>;

fn timer(ms: f64) -> Timer {
    Some(Box::pin(sleep(ms)))
}

fn due(timer: &mut Timer, cx: &mut Context<'_>) -> bool {
    timer
        .as_mut()
        .is_some_and(|t| t.as_mut().poll(cx).is_ready())
}

/// The timers and counts of one connection.
#[derive(Default)]
struct Link {
    /// The wait for hello, for `READY`, or for the other side to close.
    late: Timer,
    beat: Timer,
    interval: f64,
    beat_at: f64,
    acked: bool,
    /// Ends when the identify may be sent.
    identify: Timer,
    /// Set once this side has sent its close.
    closed: bool,
}

enum Got {
    Item(Option<Result<Message, SocketError>>),
    /// The time to wait for something is over.
    Late,
    Beat,
    Identify,
    Asked,
    Dropped,
}

/// One connection, from its start to what comes after it; `None` where nothing does.
async fn connection(
    shared: &Rc<Shared>,
    run: &Run,
    dropped: &mut Pin<Box<<Task<()> as std::future::IntoFuture>::IntoFuture>>,
) -> Option<Next> {
    let asked = Task::pending();
    run.asked.replace(asked.clone());
    run.phase.set(Phase::Connecting);
    let mut asked = Box::pin(asked.into_future());
    let url = {
        let session = shared.session.borrow();
        let resume = session.as_ref().and_then(|s| s.resume_url.as_deref());
        format!("{}?v=10&encoding=json", resume.unwrap_or(&run.url))
    };
    let mut link = Link {
        late: timer(HELLO_WAIT.get()),
        acked: true,
        ..Link::default()
    };
    let mut socket = {
        let mut connecting = Box::pin(socket::connect(url));
        let mut handshake = timer(HANDSHAKE_WAIT_MS);
        let opened = poll_fn(|cx| {
            if dropped.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            if due(&mut handshake, cx) {
                return Poll::Ready(Some(Err(ConnectError::Timeout)));
            }
            connecting.as_mut().poll(cx).map(Some)
        });
        match opened.await? {
            Ok(socket) => socket,
            Err(error) => return Some(refused(shared, run, &error)),
        }
    };
    run.phase.set(Phase::Identifying);
    loop {
        let got = poll_fn(|cx| {
            if dropped.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Got::Dropped);
            }
            if !link.closed && asked.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Got::Asked);
            }
            if due(&mut link.late, cx) {
                return Poll::Ready(Got::Late);
            }
            if due(&mut link.beat, cx) {
                return Poll::Ready(Got::Beat);
            }
            if due(&mut link.identify, cx) {
                return Poll::Ready(Got::Identify);
            }
            socket.poll_next_unpin(cx).map(Got::Item)
        });
        match got.await {
            Got::Dropped => {
                if run.closing.get() == Some(Next::Stop) {
                    shared.emit(ClientEvent::ShardReconnecting { shard_id: 0.0 });
                }
                return None;
            }
            Got::Asked => close(&mut socket, run, &mut link).await,
            Got::Late if !link.closed => {
                shared.session.take();
                run.closing.set(Some(Next::Identify));
                close(&mut socket, run, &mut link).await;
            }
            Got::Late => return Some(ended(shared, run, 1006)),
            Got::Beat => {
                if link.acked {
                    link.acked = false;
                    link.beat_at = date_now();
                    link.beat = timer(link.interval);
                    heartbeat(&mut socket, shared).await;
                } else {
                    run.closing.set(Some(Next::Resume));
                    close(&mut socket, run, &mut link).await;
                }
            }
            Got::Identify => {
                link.identify = None;
                link.late = timer(READY_WAIT_MS);
                send(&mut socket, 2.0, identify(shared, run)).await;
            }
            Got::Item(Some(Ok(Message::Text(json)))) => {
                // What comes after this side's close is not heard.
                if !link.closed {
                    take(shared, run, &mut socket, &mut link, &json).await;
                }
            }
            Got::Item(Some(Ok(Message::Close(frame)))) => {
                // The answer to a close of the other side goes out now.
                let _ = socket.flush().await;
                let code = frame.map_or(1005, |f| u16::from(f.code));
                let next = ended(shared, run, code);
                if code == RESUMING && !link.closed {
                    return unnoticed(run, link, asked, dropped).await;
                }
                return Some(next);
            }
            Got::Item(Some(Ok(_))) => {}
            Got::Item(Some(Err(error))) if !link.closed && socket::refusal(&error).is_some() => {
                let code = socket::refusal(&error).unwrap_or(1002);
                let mut late = timer(CLOSE_WAIT_MS);
                let mut over = Box::pin(socket::give_up(&mut socket, code));
                poll_fn(
                    |cx| match due(&mut late, cx) || dropped.as_mut().poll(cx).is_ready() {
                        true => Poll::Ready(()),
                        false => over.as_mut().poll(cx),
                    },
                )
                .await;
                return Some(ended(shared, run, 1006));
            }
            Got::Item(Some(Err(_)) | None) => return Some(ended(shared, run, 1006)),
        }
    }
}

/// The connection ended with the library's own code, which it takes for its own doing: only a
/// heartbeat that is not answered brings it back.
async fn unnoticed(
    run: &Run,
    mut link: Link,
    mut asked: Pin<Box<impl Future<Output = ()>>>,
    dropped: &mut Pin<Box<impl Future<Output = ()>>>,
) -> Option<Next> {
    run.phase.set(Phase::Open);
    poll_fn(|cx| {
        if dropped.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        if asked.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Some(Next::Stop));
        }
        while due(&mut link.beat, cx) {
            if !link.acked {
                return Poll::Ready(Some(Next::Resume));
            }
            link.acked = false;
            link.beat = timer(link.interval);
        }
        Poll::Pending
    })
    .await
}

/// Sends this side's close and waits for the other's.
async fn close(socket: &mut Socket, run: &Run, link: &mut Link) {
    let next = run.closing.get().unwrap_or(Next::Stop);
    link.closed = true;
    link.beat = None;
    link.identify = None;
    link.late = timer(CLOSE_WAIT_MS);
    // A connection that is gone takes none, and its end is read next.
    let _ = socket.send(socket::close(next.close_code())).await;
}

async fn send(socket: &mut Socket, op: f64, data: Value) {
    let frame = object([("op", Value::Number(op)), ("d", data)]);
    if let Ok(json) = stringify(&frame) {
        // As above: a failed send is seen by the next read.
        let _ = socket.send(Message::text(json.to_string())).await;
    }
}

async fn heartbeat(socket: &mut Socket, shared: &Shared) {
    let sequence = shared.session.borrow().as_ref().map(|s| s.sequence);
    send(socket, 1.0, sequence.map_or(Value::Null, Value::Number)).await;
}

fn identify(shared: &Shared, run: &Run) -> Value {
    let properties = object([
        ("browser", string(LIBRARY)),
        ("device", string(LIBRARY)),
        ("os", string(os_name())),
    ]);
    // The presence `discord.js` gives a client that was told none.
    let presence = object([
        ("activities", Value::Array(Vec::new())),
        ("afk", Value::Bool(false)),
        ("since", Value::Null),
        ("status", string("online")),
    ]);
    object([
        ("token", string(&run.token)),
        ("properties", properties),
        ("intents", Value::Number(shared.options.intents as f64)),
        ("compress", Value::Bool(false)),
        (
            "shard",
            Value::Array(vec![Value::Number(0.0), Value::Number(1.0)]),
        ),
        ("large_threshold", Value::Number(LARGE_THRESHOLD)),
        ("presence", presence),
    ])
}

/// `process.platform`.
fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

async fn resume(socket: &mut Socket, shared: &Shared, run: &Run) {
    let Some(session) = shared.session.borrow().clone() else {
        return;
    };
    let data = object([
        ("token", string(&run.token)),
        ("seq", Value::Number(session.sequence)),
        ("session_id", string(&session.id)),
    ]);
    send(socket, 6.0, data).await;
}

/// The connection closed.
fn ended(shared: &Shared, run: &Run, code: u16) -> Next {
    // The shard waits for no guild until it has connected again; its timer runs on.
    shared.awaited_guilds.take();
    let closing = run.closing.get();
    if closing == Some(Next::IdentifyInSilence) {
        return Next::IdentifyInSilence;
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
fn refused(shared: &Shared, run: &Run, error: &ConnectError) -> Next {
    shared.emit(ClientEvent::ShardReconnecting { shard_id: 0.0 });
    if error.is_network() {
        shared.session.take();
        return Next::Identify;
    }
    run.logged_in.settle(Err(AppError::new(error.to_string())));
    Next::Resume
}

async fn take(shared: &Rc<Shared>, run: &Run, socket: &mut Socket, link: &mut Link, json: &str) {
    let Ok(frame) = parse(json) else {
        return;
    };
    let data = frame.get("d");
    match number(&frame, "op") {
        Some(0.0) => dispatched(shared, run, &frame, &mut link.late),
        Some(1.0) => {
            link.acked = false;
            link.beat_at = date_now();
            heartbeat(socket, shared).await;
        }
        Some(10.0) => {
            link.interval = data
                .and_then(|d| number(d, "heartbeat_interval"))
                .unwrap_or_default();
            link.beat = timer((link.interval * jitter()).floor());
            let sequence = shared.session.borrow().as_ref().map(|s| s.sequence);
            if let Some(sequence) = sequence {
                shared.sequence_at_hello.set(sequence);
                run.phase.set(Phase::Open);
                link.late = None;
                resume(socket, shared, run).await;
                return;
            }
            run.phase.set(Phase::Identifying);
            // The throttler is made of the gateway's information, which may have to be asked
            // for again.
            if !shared.throttled.replace(true) {
                let _ = super::address(shared).await;
            }
            let wait = identify_wait(shared.next_identify.get() - date_now(), jitter());
            shared.next_identify.set(date_now() + wait + IDENTIFY_MS);
            link.late = None;
            link.identify = timer(wait);
        }
        Some(11.0) => {
            link.acked = true;
            shared.ping.set(date_now() - link.beat_at);
        }
        Some(7.0) => {
            run.closing.set(Some(Next::Resume));
            close(socket, run, link).await;
        }
        Some(9.0) => {
            let resumes =
                data.and_then(Value::as_bool) == Some(true) && shared.session.borrow().is_some();
            if resumes {
                // On the connection there is.
                resume(socket, shared, run).await;
            } else {
                run.closing.set(Some(Next::Identify));
                close(socket, run, link).await;
            }
        }
        _ => {}
    }
}

/// `waitForIdentify`: what is left until the next identify, and up to 1.5 s more.
fn identify_wait(left: f64, random: f64) -> f64 {
    if left > 0.0 {
        left + random * 1500.0
    } else {
        0.0
    }
}

/// `Math.random()`.
fn jitter() -> f64 {
    let mut bytes = [0_u8; 4];
    // Without random bytes the first heartbeat waits half the interval.
    match getrandom::fill(&mut bytes) {
        Ok(()) => f64::from(u32::from_le_bytes(bytes)) / 4_294_967_296.0,
        Err(_) => 0.5,
    }
}

fn dispatched(shared: &Rc<Shared>, run: &Run, frame: &Value, late: &mut Timer) {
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
            run.logged_in.settle(Ok(()));
            wait_for_guilds(shared);
        }
        "RESUMED" => {
            let now = shared.session.borrow().as_ref().map(|s| s.sequence);
            shared.emit(ClientEvent::ShardResume {
                shard_id: 0.0,
                replayed_events: now.unwrap_or_default() - shared.sequence_at_hello.get(),
            });
            run.logged_in.settle(Ok(()));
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

#[cfg(test)]
mod tests {
    use super::identify_wait;

    #[test]
    fn an_identify_that_waits_waits_a_little_longer() {
        assert_eq!(identify_wait(-1.0, 0.5).to_bits(), 0f64.to_bits());
        assert_eq!(identify_wait(4000.0, 0.5).to_bits(), 4750f64.to_bits());
    }
}
