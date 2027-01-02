//! The process's `discord.js`: the client the channel asks for, over `tokio-tungstenite` and
//! sb-net's client. What the channel cannot tell apart from `discord.js` is not built.

mod cache;
mod gateway;
#[cfg(test)]
mod handshake_test;
mod limits;
mod objects;
mod raw;
mod rest;
mod socket;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_rt::{Task, TimerHandle, date_now, detach};

pub use self::gateway::HELLO_WAIT_MS;
#[cfg(any(test, feature = "test-hooks"))]
pub use self::gateway::set_hello_wait;
#[cfg(any(test, feature = "test-hooks"))]
use sb_security::security::browser_security::TargetResolver;

use self::cache::Cache;
use self::gateway::{Run, Session};
use self::raw::{number, text};
use self::rest::{Auth, Rest, no_token};
use super::bot::client::{
    Call, ClientEvent, ClientOptions, ClientUser, DiscordClient, TextChannel,
};

/// The message of a token Discord does not take.
const INVALID_TOKEN: &str = "An invalid token was provided.";
/// How long the gateway's address is kept when the answer does not say.
const GATEWAY_KEPT_MS: f64 = 5000.0;

type Listener = Rc<dyn Fn(ClientEvent)>;

/// The answer of `/gateway/bot`, as far as it is used.
#[derive(Clone)]
struct Address {
    url: String,
    /// Sessions that may still be started, and when that number is reset.
    remaining: f64,
    reset_after: f64,
    expires_at: f64,
}

/// What a client keeps from one login to the next.
struct Shared {
    options: ClientOptions,
    /// Stands in for `discord.com`, over plain HTTP.
    host: Option<String>,
    listener: RefCell<Option<Listener>>,
    rest: RefCell<Option<Rest>>,
    cache: RefCell<Cache>,
    /// `client.user`.
    user_id: RefCell<Option<String>>,
    address: RefCell<Option<Address>>,
    /// The session a shard resumes.
    session: RefCell<Option<Session>>,
    /// Its sequence when the shard connected again.
    sequence_at_hello: Cell<f64>,
    /// The connection of the last login. `destroy` takes it away.
    run: RefCell<Option<Rc<Run>>>,
    /// One identify in five seconds, whichever connection it is on.
    next_identify: Cell<f64>,
    /// Set once the identify throttler is there, which is made for the first identify.
    throttled: Cell<bool>,
    /// Guilds `READY` named that have not come, while the shard waits for them.
    awaited_guilds: RefCell<Option<Vec<String>>>,
    guild_timer: RefCell<Option<TimerHandle>>,
    /// Dispatches that wait for the client to be ready.
    held: RefCell<VecDeque<(String, Value)>>,
    /// Set once, by the first login that gets this far.
    ready: Cell<bool>,
    /// Set by the first `destroy`, which a failed login calls too. No login takes it back.
    destroyed: Cell<bool>,
    /// `client.ws.ping`: -1 until a heartbeat is answered.
    ping: Cell<f64>,
}

impl Shared {
    fn emit(&self, event: ClientEvent) {
        let listener = self.listener.borrow().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    fn rest(&self) -> Result<Rest, AppError> {
        self.rest.borrow().clone().ok_or_else(no_token)
    }

    /// `allowedMentions` of the client, as the API names it.
    fn allowed_mentions(&self) -> Value {
        let Value::Object(options) = &self.options.allowed_mentions else {
            return Value::Null;
        };
        let mut mentions = options.clone();
        if let Some(replied) = mentions.remove("repliedUser") {
            mentions.insert("replied_user", replied);
        }
        Value::Object(mentions)
    }
}

/// `fetchGatewayInformation`.
async fn address(shared: &Shared) -> Result<Address, AppError> {
    let kept = shared.address.borrow().clone();
    if let Some(kept) = kept.filter(|a| a.expires_at > date_now()) {
        return Ok(kept);
    }
    let rest = shared.rest()?;
    let found = rest.request("GET", "gateway/bot".to_owned(), None, Auth::Token);
    let found = found.await.map_err(|error| {
        if matches!(
            error.class,
            Some(sb_contracts::ErrorClass::HttpStatus { status, .. }) if status == 401.0
        ) {
            AppError::new(INVALID_TOKEN)
        } else {
            error
        }
    })?;
    let Some(url) = text(&found, "url") else {
        return Err(AppError::new("Invalid URL"));
    };
    let limit = |key| {
        found
            .get("session_start_limit")
            .and_then(|l| number(l, key))
    };
    let reset_after = limit("reset_after").unwrap_or_default();
    let kept_for = if reset_after == 0.0 {
        GATEWAY_KEPT_MS
    } else {
        reset_after
    };
    let address = Address {
        url,
        remaining: limit("remaining").unwrap_or(1.0),
        reset_after,
        expires_at: date_now() + kept_for,
    };
    shared.address.replace(Some(address.clone()));
    Ok(address)
}

/// `token.replace(/^(Bot|Bearer)\s*/i, '')`.
fn bare(token: &str) -> &str {
    let lower = sb_js::to_lower_case(token);
    let named = ["bot", "bearer"].into_iter().find(|p| lower.starts_with(p));
    named
        .and_then(|p| token.get(sb_js::len16(p)..))
        .map_or(token, sb_js::trim_start)
}

/// One `new Client(options)`.
pub struct TwilightClient(Rc<Shared>);

impl TwilightClient {
    /// `host` is for a server that stands in for Discord's REST API; the gateway's address comes
    /// from it.
    pub fn new(options: ClientOptions, host: Option<String>) -> Self {
        Self(Rc::new(Shared {
            options,
            host,
            listener: RefCell::default(),
            rest: RefCell::default(),
            cache: RefCell::default(),
            user_id: RefCell::default(),
            address: RefCell::default(),
            session: RefCell::default(),
            sequence_at_hello: Cell::new(0.0),
            run: RefCell::default(),
            next_identify: Cell::new(0.0),
            throttled: Cell::new(false),
            awaited_guilds: RefCell::default(),
            guild_timer: RefCell::default(),
            held: RefCell::default(),
            ready: Cell::new(false),
            destroyed: Cell::new(false),
            ping: Cell::new(-1.0),
        }))
    }

    async fn connect(&self, token: &str) -> Result<(), AppError> {
        let shared = &self.0;
        if token.is_empty() {
            return Err(AppError::new(INVALID_TOKEN));
        }
        let token = bare(token);
        shared
            .rest
            .replace(Some(Rest::new(token, shared.host.as_deref())));
        let connected = self.open(token).await;
        if connected.is_err() {
            self.disconnect().await;
        }
        connected
    }

    /// `ws.connect()`.
    async fn open(&self, token: &str) -> Result<(), AppError> {
        let shared = &self.0;
        let address = address(shared).await?;
        let last = shared.run.take();
        if let Some(last) = last {
            gateway::stop(shared, &last).await;
        }
        if address.remaining < 1.0 {
            let at = sb_js::date::to_iso_string(date_now() + address.reset_after);
            return Err(AppError::new(format!(
                "Not enough sessions remaining to spawn 1 shards; only {} remaining; resets at {}",
                sb_js::number::number_to_string(address.remaining),
                at.unwrap_or_default()
            )));
        }
        let logged_in: Task<Result<(), AppError>> = Task::pending();
        let run = Rc::new(Run::new(token, address.url, logged_in.clone()));
        shared.run.replace(Some(run.clone()));
        detach("discord gateway", gateway::run(shared.clone(), run));
        logged_in.await
    }

    async fn disconnect(&self) {
        let shared = &self.0;
        if !shared.destroyed.replace(true) {
            let run = shared.run.take();
            if let Some(run) = run {
                gateway::stop(shared, &run).await;
            }
        }
        if let Some(rest) = &*shared.rest.borrow() {
            rest.clear_token();
        }
    }
}

impl DiscordClient for TwilightClient {
    fn on(&self, listener: Listener) {
        *self.0.listener.borrow_mut() = Some(listener);
    }

    fn login<'a>(&'a self, token: &'a str) -> Call<'a> {
        Box::pin(self.connect(token))
    }

    fn destroy(&self) -> Call<'_> {
        Box::pin(async move {
            self.disconnect().await;
            Ok(())
        })
    }

    fn is_ready(&self) -> bool {
        !self.0.destroyed.get() && self.0.ready.get()
    }

    fn user(&self) -> Option<ClientUser> {
        let id = self.0.user_id.borrow().clone()?;
        let tag = self.0.cache.borrow().user_tag(&id);
        Some(ClientUser { id, tag })
    }

    fn ping(&self) -> f64 {
        self.0.ping.get()
    }

    fn fetch_channel<'a>(&'a self, id: &'a str) -> Call<'a, Option<Rc<dyn TextChannel>>> {
        Box::pin(objects::fetch_channel(self.0.clone(), id))
    }

    fn put_commands<'a>(
        &'a self,
        token: &'a str,
        application_id: &'a str,
        guild_id: Option<&'a str>,
        body: Value,
    ) -> Call<'a> {
        Box::pin(async move {
            // A `REST` of its own, as the original makes one.
            let rest = Rest::alone(token, self.0.host.as_deref());
            let path = match guild_id {
                Some(guild) => {
                    format!("applications/{application_id}/guilds/{guild}/commands")
                }
                None => format!("applications/{application_id}/commands"),
            };
            rest.request("PUT", path, Some(&body), Auth::Token).await?;
            Ok(())
        })
    }
}

/// A `REST` by itself, against a stand-in for `discord.com`.
#[cfg(any(test, feature = "test-hooks"))]
pub struct RestUnderTest(Rest);

#[cfg(any(test, feature = "test-hooks"))]
impl RestUnderTest {
    pub fn new(token: &str, host: &str) -> Self {
        Self(Rest::new(token, Some(host)))
    }

    /// With the API at `base`, and names resolved by `resolver`.
    pub fn at(token: &str, base: &str, resolver: TargetResolver) -> Self {
        Self(Rest::at(token, base, Some(resolver)))
    }

    /// `rest[method](path, { body, auth })`.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        with_token: bool,
    ) -> Result<Value, AppError> {
        let method = match method {
            "POST" => "POST",
            "PUT" => "PUT",
            "PATCH" => "PATCH",
            _ => "GET",
        };
        let auth = if with_token { Auth::Token } else { Auth::Open };
        let path = path.trim_start_matches('/').to_owned();
        self.0.request(method, path, body.as_ref(), auth).await
    }
}
