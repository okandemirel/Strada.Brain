//! `App` of `@slack/bolt` 4.6.0 as this channel configures it: one token, the default
//! middleware, message, action, event and command listeners, and one of the two receivers.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_rt::{Task, start};

use super::http::{HttpReceiver, ReceivedEvent};
use super::socket::{Envelope, SocketModeClient};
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

fn id_of(value: &Value) -> Value {
    member(value, "id").clone()
}

fn is_str(value: &Value, text: &str) -> bool {
    value.as_str().is_some_and(|s| *s == text)
}

/// `getTypeAndConversation`.
fn kind_of(body: &Value) -> Option<(Kind, Value)> {
    let event = member(body, "event");
    if defined(event) {
        let mut conversation = Value::Undefined;
        match member(event, "channel") {
            channel @ Value::String(_) => conversation = channel.clone(),
            channel @ Value::Object(_) if channel.get("id").is_some() => {
                conversation = id_of(channel);
            }
            _ => {}
        }
        if event.get("channel_id").is_some() {
            conversation = member(event, "channel_id").clone();
        }
        if let Some(channel) = event.get("item").and_then(|item| item.get("channel")) {
            conversation = channel.clone();
        }
        return Some((Kind::Event, conversation));
    }
    let kind = member(body, "type");
    let channel = || match member(body, "channel") {
        Value::Undefined => Value::Undefined,
        channel => id_of(channel),
    };
    if defined(member(body, "command")) {
        return Some((Kind::Command, member(body, "channel_id").clone()));
    }
    if defined(member(body, "name")) || is_str(kind, "block_suggestion") {
        return Some((Kind::Options, channel()));
    }
    if defined(member(body, "actions"))
        || is_str(kind, "dialog_submission")
        || is_str(kind, "workflow_step_edit")
    {
        return Some((Kind::Action, channel()));
    }
    if is_str(kind, "shortcut") {
        return Some((Kind::Shortcut, Value::Undefined));
    }
    if is_str(kind, "message_action") {
        return Some((Kind::Shortcut, channel()));
    }
    if is_str(kind, "view_submission") || is_str(kind, "view_closed") {
        return Some((Kind::View, Value::Undefined));
    }
    None
}

fn present(value: &Value) -> bool {
    !matches!(value, Value::Undefined | Value::Null)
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
                                if let Some(app) = app {
                                    App(app).process(event.body, event.ack).await;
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
                listeners: RefCell::default(),
                receiver,
            }
        });
        Ok(Self(app))
    }

    fn take_envelope(&self, envelope: Envelope) {
        let this = self.clone();
        drop(start(async move {
            this.process(envelope.body, envelope.ack).await
        }));
    }

    /// `handleError`, with the handler `app.error` set.
    async fn handle_error(&self, error: SlackError) {
        let handler = self.0.listeners.borrow().error.clone();
        if let Some(handler) = handler {
            let _ = start(handler(error)).await;
        }
    }

    /// `processEvent`.
    pub async fn process(self, body: Value, ack: Ack) {
        let Some((kind, conversation)) = kind_of(&body) else {
            return;
        };
        let event = member(&body, "event").clone();
        let skips = kind == Kind::Event
            && (is_str(member(&event, "type"), "app_uninstalled")
                || is_str(member(&event, "type"), "tokens_revoked"));
        let mut bot_id = Value::Undefined;
        let mut bot_user_id = Value::Undefined;
        if !skips {
            match self.0.identity.clone().await {
                Ok(identity) => {
                    bot_id = member(&identity, "bot_id").clone();
                    bot_user_id = member(&identity, "user_id").clone();
                }
                Err(error) => {
                    self.handle_error(error).await;
                    return;
                }
            }
        }

        // `ignoreSelf` runs after an event's acknowledgement.
        let say: Option<Say> = conversation
            .as_str()
            .filter(|c| !c.is_empty())
            .map(|channel| self.say(channel.to_string_lossy()));
        if kind == Kind::Event
            && let Err(error) = ack(Value::Undefined).await
        {
            self.handle_error(error).await;
            return;
        }

        if kind == Kind::Event {
            let message_of_self = is_str(member(&event, "type"), "message")
                && is_str(member(&event, "subtype"), "bot_message")
                && member(&event, "bot_id") == &bot_id;
            let kept = is_str(member(&event, "type"), "member_joined_channel")
                || is_str(member(&event, "type"), "member_left_channel");
            let own = defined(&bot_user_id) && event.get("user") == Some(&bot_user_id) && !kept;
            if message_of_self || own {
                return;
            }
        }

        let respond = self.respond_of(&body);
        for matched in self.matching(kind, &body) {
            let done = match matched {
                Matched::Message(listener) => {
                    let Some(say) = say.clone() else {
                        continue;
                    };
                    start(listener(MessageArgs {
                        message: event.clone(),
                        say,
                    }))
                }
                Matched::Event(listener) => start(listener(EventArgs {
                    event: event.clone(),
                    body: body.clone(),
                })),
                Matched::Action(listener) => start(listener(ActionArgs {
                    ack: ack.clone(),
                    body: body.clone(),
                    action: member(&body, "actions")
                        .as_array()
                        .and_then(|a| a.first())
                        .cloned()
                        .unwrap_or(Value::Undefined),
                })),
                Matched::Command(listener) => start(listener(CommandArgs {
                    ack: ack.clone(),
                    respond: respond.clone(),
                    client: self.client(),
                    body: body.clone(),
                })),
            };
            if let Err(error) = done.await {
                self.handle_error(error).await;
            }
        }
    }

    fn matching(&self, kind: Kind, body: &Value) -> Vec<Matched> {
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
            Kind::Action => {
                let action_id = member(body, "actions")
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|a| a.get("action_id"))
                    .and_then(Value::as_str);
                if let Some(action_id) = action_id {
                    for (pattern, listener) in &listeners.actions {
                        let found = RegExp::from_str(pattern, "")
                            .is_ok_and(|mut re| re.test(action_id.units()));
                        if found {
                            matched.push(Matched::Action(listener.clone()));
                        }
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
            Kind::Options | Kind::Shortcut | Kind::View => {}
        }
        matched
    }

    /// `say(message)`: `chat.postMessage` into the conversation.
    fn say(&self, channel: String) -> Say {
        let app = self.clone();
        Rc::new(move |message| {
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
            args.insert("channel", channel.as_str());
            app.0
                .client
                .call_promise("chat.postMessage", Value::Object(args))
        })
    }

    /// `respond(message)`: a JSON POST to the request's `response_url`.
    fn respond_of(&self, body: &Value) -> Respond {
        let url = match member(body, "response_url") {
            url if present(url) => url.as_str().cloned(),
            _ => member(body, "response_urls")
                .as_array()
                .and_then(|a| a.first())
                .and_then(|a| a.get("response_url"))
                .and_then(Value::as_str)
                .cloned(),
        };
        let transport = self.0.transport.clone();
        Rc::new(move |message| {
            let (url, transport) = (url.clone(), transport.clone());
            start(async move {
                let Some(url) = url else {
                    return Err(SlackError::new("respond is not a function"));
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
                    .post(url.to_string_lossy(), headers, body.into_bytes())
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
