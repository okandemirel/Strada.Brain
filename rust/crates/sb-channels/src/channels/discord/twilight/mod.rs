//! The process's `discord.js`: the client the channel asks for, over `twilight-gateway` and
//! `twilight-http`. What the channel cannot tell apart from `discord.js` is not built.

mod cache;
mod gateway;
mod objects;
mod raw;
mod rest;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_rt::{Task, TimerHandle, detach, set_timeout};
use twilight_gateway::{CloseFrame, ConfigBuilder, Intents, MessageSender, Shard, ShardId};
use twilight_http::request::Method;

use self::cache::Cache;
use self::raw::text;
use self::rest::Rest;
use super::bot::client::{
    Call, ClientEvent, ClientOptions, ClientUser, DiscordClient, TextChannel,
};

/// The message of a token Discord does not take.
const INVALID_TOKEN: &str = "An invalid token was provided.";
/// How long `destroy` waits for the gateway to close.
const CLOSE_WAIT_MS: f64 = 5000.0;

type Listener = Rc<dyn Fn(ClientEvent)>;

/// What one login holds. A new one takes its place.
#[derive(Default)]
struct Session {
    rest: Option<Rest>,
    sender: Option<MessageSender>,
    cache: Cache,
    user: Option<ClientUser>,
    application_id: Option<String>,
    /// Guilds `READY` named that have not come.
    awaited_guilds: Vec<String>,
    /// Dispatches that wait for the client to be ready.
    held: VecDeque<(String, Value)>,
    guild_timer: Option<TimerHandle>,
    /// Settled when the gateway's task ends.
    closed: Option<Task<()>>,
}

struct Shared {
    options: ClientOptions,
    /// Stands in for `discord.com`, over plain HTTP.
    host: Option<String>,
    listener: RefCell<Option<Listener>>,
    session: RefCell<Session>,
    ready: Cell<bool>,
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
        let rest = self.session.borrow().rest.clone();
        rest.ok_or_else(|| {
            AppError::new("Expected token to be set for this request, but none was present")
        })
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

/// One `new Client(options)`.
pub struct TwilightClient(Rc<Shared>);

impl TwilightClient {
    /// `host` is for a server that stands in for Discord's REST API; the gateway's address comes
    /// from it.
    pub fn new(options: ClientOptions, host: Option<String>) -> Self {
        Self(Rc::new(Shared {
            options,
            host,
            listener: RefCell::new(None),
            session: RefCell::default(),
            ready: Cell::new(false),
            destroyed: Cell::new(false),
            ping: Cell::new(-1.0),
        }))
    }

    async fn connect(&self, token: &str) -> Result<(), AppError> {
        let shared = &self.0;
        // `token.replace(/^(Bot|Bearer)\s*/i, '')`.
        let lower = sb_js::to_lower_case(token);
        let token = ["bot", "bearer"]
            .iter()
            .find(|p| lower.starts_with(**p))
            .map_or(token, |p| {
                token
                    .get(sb_js::len16(p)..)
                    .map_or(token, sb_js::trim_start)
            });
        if token.is_empty() {
            return Err(AppError::new(INVALID_TOKEN));
        }
        let rest = Rest::new(token, shared.host.as_deref());
        shared.destroyed.set(false);
        shared.ready.set(false);
        *shared.session.borrow_mut() = Session {
            rest: Some(rest.clone()),
            ..Session::default()
        };

        let found = rest.request(Method::Get, "gateway/bot".to_owned(), None);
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

        let intents = Intents::from_bits_truncate(shared.options.intents);
        let config = ConfigBuilder::new(token.to_owned(), intents)
            .proxy_url(url)
            .build();
        let shard = Shard::with_config(ShardId::ONE, config);
        let logged_in: Task<Result<(), AppError>> = Task::pending();
        let closed: Task<()> = Task::pending();
        {
            let mut session = shared.session.borrow_mut();
            session.sender = Some(shard.sender());
            session.closed = Some(closed.clone());
        }
        let run = gateway::run(shared.clone(), shard, logged_in.clone(), closed);
        detach("discord gateway", run);
        logged_in.await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        let shared = &self.0;
        shared.destroyed.set(true);
        shared.ready.set(false);
        let (sender, closed, timer) = {
            let mut session = shared.session.borrow_mut();
            (
                session.sender.take(),
                session.closed.take(),
                session.guild_timer.take(),
            )
        };
        if let Some(timer) = timer {
            timer.clear();
        }
        let (Some(sender), Some(closed)) = (sender, closed) else {
            return Ok(());
        };
        // A channel that is gone has nothing left to close.
        if sender.close(CloseFrame::NORMAL).is_ok() {
            let give_up = closed.clone();
            let timer = set_timeout(CLOSE_WAIT_MS, move || give_up.settle(()));
            closed.await;
            timer.clear();
        }
        Ok(())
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
        Box::pin(self.disconnect())
    }

    fn is_ready(&self) -> bool {
        !self.0.destroyed.get() && self.0.ready.get()
    }

    fn user(&self) -> Option<ClientUser> {
        self.0.session.borrow().user.clone()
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
            let rest = Rest::new(token, self.0.host.as_deref());
            let path = match guild_id {
                Some(guild) => {
                    format!("applications/{application_id}/guilds/{guild}/commands")
                }
                None => format!("applications/{application_id}/commands"),
            };
            rest.request(Method::Put, path, Some(&body)).await?;
            Ok(())
        })
    }
}
