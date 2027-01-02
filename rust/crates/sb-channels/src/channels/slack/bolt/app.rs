//! `App` of `@slack/bolt` 4.6.0 as this channel configures it: one token, the default
//! middleware, message, action, event and command listeners, and one of the two receivers.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_rt::{Task, Thrown, detach, start};

use super::console::{self, APP, Level, RECEIVER};
use super::http::{HttpReceiver, ReceivedEvent};
use super::socket::{Envelope, SocketModeClient};
use super::value::{has, is_truthy, read, reading, to_text, type_of};
use super::web::{
    HttpTransport, SLACK_API_URL, SOCKET_MODE_RETRIES, TEN_RETRIES_IN_ABOUT_THIRTY_MINUTES,
    Transport, WebClient, WebClientOptions,
};
use super::{
    Ack, ActionArgs, AppFactory, AppOptions, BoltApp, Call, CommandArgs, EventArgs, ListenOptions,
    Listener, MessageArgs, Respond, Say, SlackError, WebApi, member,
};

/// What the process gives every `App`.
#[derive(Clone)]
pub struct Environment {
    /// Slack's Web API.
    pub api_url: String,
    /// `Math.random`.
    pub random: Rc<dyn Fn() -> f64>,
}

impl Environment {
    pub fn process(random: Rc<dyn Fn() -> f64>) -> Self {
        Self {
            api_url: SLACK_API_URL.to_owned(),
            random,
        }
    }
}

/// `new App(options)` of this process.
pub fn app_factory(environment: Environment) -> AppFactory {
    Rc::new(move |options| {
        let transport: Rc<dyn Transport> = Rc::new(HttpTransport::new(options.agent.clone())?);
        let app = App::new(options, &environment, transport)?;
        Ok(Rc::new(app) as Rc<dyn BoltApp>)
    })
}

#[derive(Default)]
struct Listeners {
    messages: Vec<Listener<MessageArgs>>,
    actions: Vec<(String, Listener<ActionArgs>)>,
    events: Vec<(String, Listener<EventArgs>)>,
    commands: Vec<(String, Listener<CommandArgs>)>,
    error: Option<Listener<SlackError>>,
}

/// The listeners in the order they were registered.
enum Matched {
    Message(Listener<MessageArgs>),
    Action(Listener<ActionArgs>),
    Event(Listener<EventArgs>),
    Command(Listener<CommandArgs>),
}

enum Receiver {
    Socket(SocketModeClient),
    Http(HttpReceiver),
}

struct Inner {
    token: String,
    client: WebClient,
    transport: Rc<dyn Transport>,
    /// `auth.test` for the bot's own ids, made with the `App`.
    identity: Call,
    /// Whether a payload has waited for `identity`.
    identity_asked: Cell<bool>,
    listeners: RefCell<Listeners>,
    receiver: Receiver,
}

/// `App`. Clones are the same app.
#[derive(Clone)]
pub struct App(Rc<Inner>);

/// What an incoming request is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Event,
    Command,
    Options,
    Action,
    Shortcut,
    View,
}

fn defined(value: &Value) -> bool {
    !matches!(value, Value::Undefined)
}

fn is_str(value: &Value, text: &str) -> bool {
    value.as_str().is_some_and(|s| *s == text)
}

/// `getTypeAndConversation`: what the request is, and the conversation it names.
fn kind_of(body: &Value) -> Result<Option<(Kind, Value)>, SlackError> {
    let event = read(body, "event")?;
    if defined(event) {
        let mut conversation = Value::Undefined;
        if has(event, "channel")? {
            match member(event, "channel") {
                channel @ Value::String(_) => conversation = channel.clone(),
                channel @ (Value::Null | Value::Object(_) | Value::Array(_))
                    if has(channel, "id")? =>
                {
                    conversation = member(channel, "id").clone();
                }
                _ => {}
            }
        }
        if has(event, "channel_id")? {
            conversation = member(event, "channel_id").clone();
        }
        if has(event, "item")? && has(member(event, "item"), "channel")? {
            conversation = member(member(event, "item"), "channel").clone();
        }
        return Ok(Some((Kind::Event, conversation)));
    }
    let kind = member(body, "type");
    let channel = || match member(body, "channel") {
        Value::Undefined => Ok(Value::Undefined),
        channel => read(channel, "id").cloned(),
    };
    Ok(if defined(member(body, "command")) {
        Some((Kind::Command, member(body, "channel_id").clone()))
    } else if defined(member(body, "name")) || is_str(kind, "block_suggestion") {
        Some((Kind::Options, channel()?))
    } else if defined(member(body, "actions"))
        || is_str(kind, "dialog_submission")
        || is_str(kind, "workflow_step_edit")
    {
        Some((Kind::Action, channel()?))
    } else if is_str(kind, "shortcut") {
        Some((Kind::Shortcut, Value::Undefined))
    } else if is_str(kind, "message_action") {
        Some((Kind::Shortcut, channel()?))
    } else if is_str(kind, "view_submission") || is_str(kind, "view_closed") {
        Some((Kind::View, Value::Undefined))
    } else {
        None
    })
}

/// `isBodyWithTypeEnterpriseInstall` and `buildSource`: nothing here uses the workspace and the
/// user they find, but a payload in which they cannot be read goes no further.
fn check_source(kind: Kind, body: &Value) -> Result<(), SlackError> {
    let user_of = |body: &Value| read(member(body, "user"), "id").map(drop);
    match kind {
        Kind::Event => {
            let first = member(body, "authorizations")
                .as_array()
                .and_then(<[Value]>::first);
            if let Some(first) = first {
                read(first, "is_enterprise_install")?;
            }
            let event = member(body, "event");
            match member(event, "user") {
                Value::String(_) => return Ok(()),
                Value::Null | Value::Object(_) | Value::Array(_) => return user_of(event),
                _ => {}
            }
            let channel = member(event, "channel");
            if defined(channel) && channel.as_str().is_none() && has(channel, "creator")? {
                return Ok(());
            }
            match member(event, "subteam") {
                Value::Undefined => Ok(()),
                subteam => read(subteam, "created_by").map(drop),
            }
        }
        Kind::Command => Ok(()),
        _ => {
            let installed = kind == Kind::View
                && is_truthy(read(member(body, "view"), "app_installed_team_id")?);
            if !installed && !present(member(body, "team")) {
                read(member(body, "user"), "team_id")?;
            }
            user_of(body)
        }
    }
}

fn present(value: &Value) -> bool {
    !matches!(value, Value::Undefined | Value::Null)
}

/// `const [payload] = actions`; the body itself where it has none.
fn action_of(body: &Value) -> Result<Value, SlackError> {
    match member(body, "actions") {
        Value::Undefined => Ok(body.clone()),
        Value::Array(actions) => Ok(actions.first().cloned().unwrap_or(Value::Undefined)),
        Value::String(text) => Ok(text
            .to_string_lossy()
            .chars()
            .next()
            .map_or(Value::Undefined, |first| Value::from(first.to_string()))),
        other => {
            let shown = match other {
                Value::Object(_) => "object".to_owned(),
                other => format!("{} {}", type_of(other), to_text(other)),
            };
            Err(SlackError::new(format!(
                "{shown} is not iterable (cannot read property Symbol(Symbol.iterator))"
            )))
        }
    }
}

/// The URL `respond` posts to; `None` where the listener is given no `respond`.
fn response_url(body: &Value) -> Result<Option<Value>, SlackError> {
    let url = member(body, "response_url");
    if is_truthy(url) {
        return Ok(Some(url.clone()));
    }
    Ok(match member(body, "response_urls") {
        Value::Null => return Err(reading(&Value::Null, "length")),
        Value::Array(urls) => match urls.first() {
            Some(first) => Some(read(first, "response_url")?.clone()),
            None => None,
        },
        _ => None,
    })
}

impl App {
    /// The constructor: its errors, and the `auth.test` it starts.
    pub fn new(
        options: AppOptions,
        environment: &Environment,
        transport: Rc<dyn Transport>,
    ) -> Result<Self, SlackError> {
        let client_options = |retry| WebClientOptions {
            base_url: environment.api_url.clone(),
            retry,
            transport: transport.clone(),
            random: environment.random.clone(),
        };
        let client = WebClient::new(
            &options.token,
            None,
            client_options(TEN_RETRIES_IN_ABOUT_THIRTY_MINUTES),
        );
        let app_token = if options.socket_mode {
            let Some(app_token) = options.app_token.clone() else {
                return Err(SlackError::coded(
                    "You must provide an appToken when socketMode is set to true. To generate an appToken see: https://api.slack.com/apis/connections/socket#token",
                    "slack_bolt_app_initialization_error",
                ));
            };
            if app_token.is_empty() {
                return Err(SlackError::new(
                    "Must provide an App-Level Token when initializing a Socket Mode Client",
                ));
            }
            Some(app_token)
        } else {
            None
        };
        let socket_options = app_token
            .as_deref()
            .map(|token| (token, client_options(SOCKET_MODE_RETRIES)));

        let mut args = Object::new();
        args.insert("token", options.token.as_str());
        let identity = client.call_promise("auth.test", Value::Object(args));

        let app = Rc::new_cyclic(|weak: &Weak<Inner>| {
            let receiver = match socket_options {
                Some((token, web_options)) => {
                    let web = WebClient::new("", Some(token), web_options);
                    let app = weak.clone();
                    Receiver::Socket(SocketModeClient::new(
                        web,
                        options.agent.clone(),
                        Rc::new(move |envelope: Envelope| {
                            if let Some(app) = app.upgrade() {
                                App(app).take_envelope(envelope);
                            }
                        }),
                    ))
                }
                None => {
                    let app = weak.clone();
                    Receiver::Http(HttpReceiver::new(
                        options.signing_secret.clone(),
                        options.port,
                        Rc::new(move |event: ReceivedEvent| {
                            let app = app.upgrade();
                            start(async move {
                                match app {
                                    Some(app) => App(app).process(event.body, event.ack).await,
                                    None => Ok(()),
                                }
                            })
                        }),
                    ))
                }
            };
            Inner {
                token: options.token.clone(),
                client,
                transport,
                identity,
                identity_asked: Cell::new(false),
                listeners: RefCell::default(),
                receiver,
            }
        });
        // A token refused before any payload has come is a rejection nobody handles.
        let watched = app.clone();
        detach("Bolt's auth.test", async move {
            match watched.identity.clone().await {
                Err(error) if !watched.identity_asked.get() => Err(Thrown(error.message)),
                _ => Ok(()),
            }
        });
        Ok(Self(app))
    }

    fn take_envelope(&self, envelope: Envelope) {
        // What it throws, the receiver writes to the console. A body without members it cannot
        // name throws there again.
        let kind = (!matches!(envelope.body, Value::Null | Value::Undefined))
            .then(|| to_text(member(&envelope.body, "type")));
        let processed = start(self.clone().process(envelope.body, envelope.ack));
        processed.react(move |done| {
            if let (Err(error), Some(kind)) = (done, kind) {
                let thrown = match error.message.starts_with("Cannot ")
                    || error.message.ends_with(" is not a function")
                    || error.message.contains(" is not iterable")
                {
                    true => "TypeError",
                    false => "Error",
                };
                console::line(
                    Level::Error,
                    RECEIVER,
                    &format!(
                        "An unhandled error occurred while Bolt processed (type: {kind}, error: {thrown}: {})",
                        error.message
                    ),
                );
            }
        });
    }

    /// `handleError`, with the handler `app.error` set.
    async fn handle_error(&self, error: SlackError) {
        let handler = self.0.listeners.borrow().error.clone();
        if let Some(handler) = handler {
            let _ = start(handler(error)).await;
        }
    }

    /// `processEvent`: what it throws is the receiver's to answer.
    pub async fn process(self, body: Value, ack: Ack) -> Result<(), SlackError> {
        let Some((kind, conversation)) = kind_of(&body)? else {
            console::line(
                Level::Warn,
                APP,
                "Could not determine the type of an incoming event. No listeners will be called.",
            );
            return Ok(());
        };
        check_source(kind, &body)?;
        let event = member(&body, "event").clone();
        let event_type = member(&event, "type");
        let mut bot_id = Value::Undefined;
        let mut bot_user_id = Value::Undefined;
        if !is_str(event_type, "app_uninstalled") && !is_str(event_type, "tokens_revoked") {
            self.0.identity_asked.set(true);
            match self.0.identity.clone().await {
                Ok(identity) => {
                    bot_id = member(&identity, "bot_id").clone();
                    bot_user_id = member(&identity, "user_id").clone();
                }
                Err(error) => {
                    console::line(
                        Level::Warn,
                        APP,
                        "Authorization of incoming event did not succeed. No listeners will be called.",
                    );
                    self.handle_error(error).await;
                    return Ok(());
                }
            }
        }

        let action = match kind {
            Kind::Action => action_of(&body)?,
            _ => Value::Undefined,
        };
        let respond = self.respond_to(response_url(&body)?);

        if kind == Kind::Event {
            // A function's step is acknowledged by whoever completes it.
            if !is_str(event_type, "function_executed") {
                ack(Value::Undefined).await?;
            }
            // `ignoreSelf`.
            let message_of_self = is_str(event_type, "message")
                && is_str(member(&event, "subtype"), "bot_message")
                && member(&event, "bot_id") == &bot_id;
            let kept = is_str(event_type, "member_joined_channel")
                || is_str(event_type, "member_left_channel");
            let own = defined(&bot_user_id) && event.get("user") == Some(&bot_user_id) && !kept;
            if message_of_self || own {
                return Ok(());
            }
        }

        let matched = match self.matching(kind, &body, &action) {
            Ok(matched) => matched,
            Err(error) => {
                self.handle_error(error).await;
                return Ok(());
            }
        };
        for matched in matched {
            let done = match matched {
                Matched::Message(listener) => start(listener(MessageArgs {
                    message: event.clone(),
                    say: self.say(conversation.clone()),
                })),
                Matched::Event(listener) => start(listener(EventArgs {
                    event: event.clone(),
                    body: body.clone(),
                })),
                Matched::Action(listener) => start(listener(ActionArgs {
                    ack: ack.clone(),
                    body: body.clone(),
                    action: action.clone(),
                })),
                Matched::Command(listener) => start(listener(CommandArgs {
                    ack: ack.clone(),
                    respond: respond.clone(),
                    body: body.clone(),
                })),
            };
            if let Err(error) = done.await {
                self.handle_error(error).await;
            }
        }
        Ok(())
    }

    fn matching(
        &self,
        kind: Kind,
        body: &Value,
        action: &Value,
    ) -> Result<Vec<Matched>, SlackError> {
        let listeners = self.0.listeners.borrow();
        let mut matched = Vec::new();
        match kind {
            Kind::Event => {
                let name = member(member(body, "event"), "type");
                if is_str(name, "message") {
                    matched.extend(listeners.messages.iter().cloned().map(Matched::Message));
                }
                matched.extend(
                    listeners
                        .events
                        .iter()
                        .filter(|(wanted, _)| is_str(name, wanted))
                        .map(|(_, l)| Matched::Event(l.clone())),
                );
            }
            // `onlyActions`, then `matchConstraints`.
            Kind::Action if is_truthy(action) => {
                let has_id = has(action, "action_id")?;
                let action_id = match member(action, "action_id") {
                    Value::Undefined => return Ok(matched),
                    Value::String(id) if has_id => id,
                    other => {
                        read(other, "match")?;
                        return Err(SlackError::new("payload.action_id.match is not a function"));
                    }
                };
                for (pattern, listener) in &listeners.actions {
                    let found = RegExp::from_str(pattern, "")
                        .is_ok_and(|mut re| re.test(action_id.units()));
                    if found {
                        matched.push(Matched::Action(listener.clone()));
                    }
                }
            }
            Kind::Command => {
                let name = member(body, "command");
                matched.extend(
                    listeners
                        .commands
                        .iter()
                        .filter(|(wanted, _)| is_str(name, wanted))
                        .map(|(_, l)| Matched::Command(l.clone())),
                );
            }
            Kind::Action | Kind::Options | Kind::Shortcut | Kind::View => {}
        }
        Ok(matched)
    }

    /// `say(message)`: `chat.postMessage` into the conversation. A listener whose payload names
    /// none is given no `say`, and its call throws.
    fn say(&self, channel: Value) -> Say {
        let app = self.clone();
        Rc::new(move |message| {
            if !is_truthy(&channel) {
                let failed: Call = Task::pending();
                failed.settle(Err(SlackError::new("say is not a function")));
                return failed;
            }
            let mut args = match &message {
                Value::Object(object) => object.clone(),
                text => {
                    let mut args = Object::new();
                    args.insert("token", app.0.token.as_str());
                    args.insert("text", text.clone());
                    args
                }
            };
            args.insert("token", app.0.token.as_str());
            args.insert("channel", channel.clone());
            app.0
                .client
                .call_promise("chat.postMessage", Value::Object(args))
        })
    }

    /// `respond(message)`: a JSON POST to the request's `response_url`.
    fn respond_to(&self, url: Option<Value>) -> Respond {
        let transport = self.0.transport.clone();
        Rc::new(move |message| {
            let (url, transport) = (url.clone(), transport.clone());
            start(async move {
                let Some(url) = url else {
                    return Err(SlackError::new("ctx.respond is not a function"));
                };
                let message = match &message {
                    Value::String(text) => {
                        let mut args = Object::new();
                        args.insert("text", text.clone());
                        Value::Object(args)
                    }
                    other => other.clone(),
                };
                let body = json::stringify(&message)
                    .map_err(|e| SlackError::new(e.message.to_string()))?;
                let headers = vec![
                    (
                        "accept".to_owned(),
                        "application/json, text/plain, */*".to_owned(),
                    ),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ];
                let answer = transport
                    .post_following(to_text(&url), headers, body.into_bytes())
                    .await
                    .map_err(SlackError::new)?;
                if !(200..300).contains(&answer.status) {
                    return Err(SlackError::new(format!(
                        "Request failed with status code {}",
                        answer.status
                    )));
                }
                Ok(())
            })
        })
    }
}

impl BoltApp for App {
    fn client(&self) -> Rc<dyn WebApi> {
        Rc::new(self.0.client.clone())
    }

    fn message(&self, listener: Listener<MessageArgs>) {
        self.0.listeners.borrow_mut().messages.push(listener);
    }

    fn action(&self, pattern: &str, listener: Listener<ActionArgs>) {
        let entry = (pattern.to_owned(), listener);
        self.0.listeners.borrow_mut().actions.push(entry);
    }

    fn event(&self, name: &str, listener: Listener<EventArgs>) {
        let entry = (name.to_owned(), listener);
        self.0.listeners.borrow_mut().events.push(entry);
    }

    fn command(&self, name: &str, listener: Listener<CommandArgs>) {
        let entry = (name.to_owned(), listener);
        self.0.listeners.borrow_mut().commands.push(entry);
    }

    fn error(&self, handler: Listener<SlackError>) {
        self.0.listeners.borrow_mut().error = Some(handler);
    }

    fn start(&self, listen: Option<ListenOptions>) -> Call<()> {
        match &self.0.receiver {
            Receiver::Socket(socket) => socket.start(),
            Receiver::Http(http) => http.start(listen),
        }
    }

    fn stop_receiver(&self) -> Option<Call<()>> {
        Some(match &self.0.receiver {
            Receiver::Socket(socket) => {
                socket.disconnect();
                let stopped: Call<()> = Task::pending();
                stopped.settle(Ok(()));
                stopped
            }
            Receiver::Http(http) => http.stop(),
        })
    }
}
