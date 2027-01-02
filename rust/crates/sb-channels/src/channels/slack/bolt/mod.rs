//! What the channel uses of `@slack/bolt` 4.6.0, with the `@slack/web-api`, `@slack/socket-mode`
//! and HTTP receiver behind it. The traits stand where the original's tests put their mocks; the
//! process's implementations are in the submodules.

pub mod app;
pub mod console;
pub mod dial;
pub mod encode;
pub mod http;
pub mod socket;
pub mod tls;
pub mod value;
pub mod web;

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_net::common::env_proxy::EnvProxyAgent;
use sb_rt::Task;

/// What a Slack call, a listener or the framework throws.
#[derive(Clone, Debug, Default, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct SlackError {
    pub message: String,
    /// `error.code`.
    pub code: Option<String>,
    /// `error.statusCode`.
    pub status_code: Option<f64>,
    /// `error.retryAfter`, in seconds.
    pub retry_after: Option<f64>,
}

impl SlackError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn coded(message: impl Into<String>, code: &str) -> Self {
        Self {
            message: message.into(),
            code: Some(code.to_owned()),
            ..Self::default()
        }
    }

    /// `${error}`.
    fn shown(&self) -> String {
        let of_the_language = self.message.starts_with("Cannot ")
            || self.message.ends_with(" is not a function")
            || self.message.contains(" is not iterable");
        let name = if of_the_language {
            "TypeError"
        } else {
            "Error"
        };
        format!("{name}: {}", self.message)
    }
}

impl From<SlackError> for AppError {
    fn from(error: SlackError) -> Self {
        let mut thrown = AppError::new(error.message);
        thrown.code = error.code;
        thrown
    }
}

/// The promise of one call.
pub type Call<T = Value> = Task<Result<T, SlackError>>;

/// `files.uploadV2` of one Buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Upload {
    pub channel_id: String,
    pub file: Rc<[u8]>,
    pub filename: JsString,
    pub initial_comment: Option<JsString>,
    pub title: Option<JsString>,
    pub thread_ts: Option<String>,
}

/// `app.client`, a `WebClient`.
pub trait WebApi {
    /// `client.<method>(args)`; a member that is `Undefined` is not sent.
    fn call(&self, method: &str, args: Value) -> Call;

    /// `client.files.uploadV2(upload)`.
    fn upload(&self, upload: Upload) -> Call<()>;
}

/// `say(message)`: a string or the arguments of `chat.postMessage`.
pub type Say = Rc<dyn Fn(Value) -> Call>;
/// `ack(response)`; `Undefined` for a bare `ack()`.
pub type Ack = Rc<dyn Fn(Value) -> Call<()>>;
/// `respond(message)`.
pub type Respond = Rc<dyn Fn(Value) -> Call<()>>;

#[derive(Clone)]
pub struct MessageArgs {
    pub message: Value,
    pub say: Say,
}

#[derive(Clone)]
pub struct ActionArgs {
    pub ack: Ack,
    pub body: Value,
    pub action: Value,
}

#[derive(Clone)]
pub struct EventArgs {
    pub event: Value,
    pub body: Value,
}

#[derive(Clone)]
pub struct CommandArgs {
    pub ack: Ack,
    pub respond: Respond,
    pub body: Value,
}

/// A listener: an `async` function of its arguments.
pub type Listener<A> = Rc<dyn Fn(A) -> LocalFuture<'static, Result<(), SlackError>>>;

/// `{ port, host }` of `app.start`, for the HTTP receiver.
#[derive(Clone, Debug, PartialEq)]
pub struct ListenOptions {
    pub port: f64,
    pub host: String,
}

/// What `new App(…)` is given.
#[derive(Clone, Debug)]
pub struct AppOptions {
    pub token: String,
    pub signing_secret: String,
    pub app_token: Option<String>,
    pub socket_mode: bool,
    pub port: Option<f64>,
    /// The environment's proxy, for every connection Bolt makes.
    pub agent: Option<EnvProxyAgent>,
}

/// `App`.
pub trait BoltApp {
    fn client(&self) -> Rc<dyn WebApi>;
    fn message(&self, listener: Listener<MessageArgs>);
    /// `app.action(/pattern/, …)`.
    fn action(&self, pattern: &str, listener: Listener<ActionArgs>);
    fn event(&self, name: &str, listener: Listener<EventArgs>);
    fn command(&self, name: &str, listener: Listener<CommandArgs>);
    /// `app.error(handler)`.
    fn error(&self, handler: Listener<SlackError>);
    fn start(&self, listen: Option<ListenOptions>) -> Call<()>;
    /// `app.receiver.stop()`; `None` where the receiver has no `stop`.
    fn stop_receiver(&self) -> Option<Call<()>>;
}

/// `new App(options)`, which may throw.
pub type AppFactory = Rc<dyn Fn(AppOptions) -> Result<Rc<dyn BoltApp>, SlackError>>;

/// The member `key` of an object; `Undefined` where there is none.
pub(crate) fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static UNDEFINED: Value = Value::Undefined;
    value.get(key).unwrap_or(&UNDEFINED)
}
