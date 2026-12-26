//! The stand-ins for discord.js that the replayed scenarios and the ported tests share: the same
//! ones `rust/fixtures/sb-channels/W3-CH2/record.ts` puts before the original.
#![allow(clippy::unwrap_used, clippy::string_slice, dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_channels::channels::discord::bot::client::Reaction;
use sb_channels::channels::discord::bot::client::*;
use sb_channels::channels::discord::bot::{DiscordDeps, Media, ProcessMedia};
use sb_contracts::{AppError, ErrorClass, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_net::utils::media_processor::{DownloadedMedia, MediaValidationResult};
use sb_security::security::auth::{AuthManager, AuthOptions};

use crate::common::*;

/// What one call of the stand-in does.
#[derive(Clone, Debug)]
pub enum Step {
    Ok,
    Hang,
    Fail(AppError),
}

pub fn failure(spec: &Value) -> AppError {
    if let Some(message) = spec.as_str() {
        return AppError::new(message.to_string_lossy());
    }
    let mut error = AppError::new(str_of(spec, "message").unwrap());
    if let Some(status) = num_of(spec, "status") {
        error.class = Some(ErrorClass::HttpStatus {
            status,
            retry_after_ms: num_of(spec, "retryAfter"),
        });
    }
    error
}

/// What the stand-in's Discord holds.
pub struct World {
    pub plans: RefCell<HashMap<String, VecDeque<Step>>>,
    pub channels: RefCell<HashMap<String, String>>,
    pub user: Option<ClientUser>,
    pub ping: Cell<f64>,
    pub ready: Cell<bool>,
    pub downloads: RefCell<HashMap<String, (Vec<u8>, String)>>,
    pub gates: Gates,
    messages: Cell<u32>,
    listener: RefCell<Option<Rc<dyn Fn(ClientEvent)>>>,
    logged_in: Cell<bool>,
}

impl World {
    pub fn new(input: &Value) -> Rc<Self> {
        let mut plans = HashMap::new();
        if let Some(Value::Object(given)) = input.get("plans") {
            for (key, steps) in given.iter() {
                let steps = steps.as_array().unwrap().iter().map(|step| {
                    match step.as_str().map(JsString::to_string_lossy).as_deref() {
                        Some("ok") => Step::Ok,
                        Some("hang") => Step::Hang,
                        _ => Step::Fail(failure(step)),
                    }
                });
                plans.insert(key.to_string_lossy(), steps.collect());
            }
        }
        let channels = match input.get("channels") {
            Some(Value::Object(given)) => given
                .iter()
                .map(|(id, kind)| {
                    (
                        id.to_string_lossy(),
                        kind.as_str().unwrap().to_string_lossy(),
                    )
                })
                .collect(),
            _ => HashMap::from([("c1".to_owned(), "text".to_owned())]),
        };
        let user = match input.get("user") {
            None => Some(ClientUser {
                id: "app1".to_owned(),
                tag: Some("Bot#1".to_owned()),
            }),
            Some(Value::Null) => None,
            Some(user) => Some(ClientUser {
                id: str_of(user, "id").unwrap(),
                tag: str_of(user, "tag"),
            }),
        };
        let mut downloads = HashMap::new();
        if let Some(Value::Object(given)) = input.get("downloads") {
            for (url, found) in given.iter() {
                downloads.insert(
                    url.to_string_lossy(),
                    (
                        unbase64(&str_of(found, "data").unwrap()),
                        str_of(found, "mimeType").unwrap(),
                    ),
                );
            }
        }
        Rc::new(Self {
            plans: RefCell::new(plans),
            channels: RefCell::new(channels),
            user,
            ping: Cell::new(num_of(input, "ping").unwrap_or(50.0)),
            ready: Cell::new(input.get("ready").and_then(Value::as_bool).unwrap_or(true)),
            downloads: RefCell::new(downloads),
            gates: Gates::default(),
            messages: Cell::new(0),
            listener: RefCell::new(None),
            logged_in: Cell::new(false),
        })
    }

    pub fn emit(&self, event: ClientEvent) {
        let listener = self.listener.borrow().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    pub fn plan(&self, key: &str, step: Step) {
        self.plans
            .borrow_mut()
            .entry(key.to_owned())
            .or_default()
            .push_back(step);
    }

    /// One call of the stand-in: the next step of its plan. Taken at the call.
    fn op(self: &Rc<Self>, key: String) -> LocalFuture<'static, Result<(), AppError>> {
        let step = self
            .plans
            .borrow_mut()
            .get_mut(&key)
            .and_then(VecDeque::pop_front);
        let held = matches!(step, Some(Step::Hang)).then(|| self.gates.wait(&key));
        Box::pin(async move {
            match step {
                Some(Step::Fail(error)) => Err(error),
                Some(Step::Hang) => match held {
                    Some(held) => held.await.map_err(AppError::new),
                    None => Ok(()),
                },
                _ => Ok(()),
            }
        })
    }

    pub fn deps(self: &Rc<Self>, media: Option<Rc<dyn Media>>) -> DiscordDeps {
        let world = self.clone();
        let ids = Rc::new(Cell::new(0_u32));
        DiscordDeps {
            client: Rc::new(move |options| {
                log(format!(
                    "new {}",
                    js(&obj([
                        ("intents", sb_replay::number(options.intents as f64)),
                        (
                            "partials",
                            array(
                                options
                                    .partials
                                    .iter()
                                    .map(|p| sb_replay::number(f64::from(*p)))
                            )
                        ),
                        ("allowedMentions", options.allowed_mentions.clone()),
                    ]))
                ));
                Rc::new(FakeClient(world.clone())) as Rc<dyn DiscordClient>
            }),
            media: media.unwrap_or_else(|| Rc::new(FakeMedia(self.clone()))),
            random_uuid: Rc::new(move || {
                ids.set(ids.get() + 1);
                format!("{:08}-0000-4000-8000-000000000000", ids.get())
            }),
        }
    }
}

pub fn auth(input: Option<&Value>) -> AuthManager {
    let set = |key: &str, default: &[&str]| -> std::collections::HashSet<String> {
        match input.and_then(|a| a.get(key)).and_then(Value::as_array) {
            Some(items) => items
                .iter()
                .map(|v| v.as_str().unwrap().to_string_lossy())
                .collect(),
            None => default.iter().map(|s| (*s).to_owned()).collect(),
        }
    };
    AuthManager::new(
        &[],
        AuthOptions {
            allowed_discord_ids: set("ids", &["u1", "u2"]),
            allowed_discord_roles: set("roles", &["r1"]),
            ..AuthOptions::default()
        },
    )
}

/// The real media functions, with a download that answers from the world.
pub struct FakeMedia(pub Rc<World>);

impl Media for FakeMedia {
    fn mime_to_attachment_type(&self, mime_type: Option<&str>) -> String {
        ProcessMedia::default().mime_to_attachment_type(mime_type)
    }

    fn validate_media_attachment(
        &self,
        mime_type: Option<&str>,
        size: f64,
        attachment_type: &str,
    ) -> MediaValidationResult {
        ProcessMedia::default().validate_media_attachment(mime_type, size, attachment_type)
    }

    fn download_media<'a>(
        &'a self,
        url: &'a str,
    ) -> LocalFuture<'a, Result<Option<DownloadedMedia>, AppError>> {
        log(format!("download {url}"));
        let step = self.0.op(format!("download:{url}"));
        let found = self.0.downloads.borrow().get(url).cloned();
        Box::pin(async move {
            step.await?;
            Ok(found.map(|(data, mime_type)| DownloadedMedia {
                size: data.len() as f64,
                data,
                mime_type,
            }))
        })
    }

    fn validate_magic_bytes(&self, data: &[u8], mime_type: &str) -> Result<bool, AppError> {
        ProcessMedia::default().validate_magic_bytes(data, mime_type)
    }
}

pub struct FakeClient(pub Rc<World>);

impl DiscordClient for FakeClient {
    fn on(&self, listener: Rc<dyn Fn(ClientEvent)>) {
        self.0.listener.replace(Some(listener));
    }

    fn login<'a>(&'a self, token: &'a str) -> Call<'a> {
        log(format!("login {token}"));
        let step = self.0.op("login".to_owned());
        Box::pin(async move {
            step.await?;
            self.0.logged_in.set(true);
            Ok(())
        })
    }

    fn destroy(&self) -> Call<'_> {
        log("destroy");
        self.0.op("destroy".to_owned())
    }

    fn is_ready(&self) -> bool {
        self.0.ready.get()
    }

    fn user(&self) -> Option<ClientUser> {
        self.0
            .logged_in
            .get()
            .then(|| self.0.user.clone())
            .flatten()
    }

    fn ping(&self) -> f64 {
        self.0.ping.get()
    }

    fn fetch_channel<'a>(&'a self, id: &'a str) -> Call<'a, Option<Rc<dyn TextChannel>>> {
        log(format!("fetch {id}"));
        let step = self.0.op(format!("fetch:{id}"));
        Box::pin(async move {
            step.await?;
            let kind = self.0.channels.borrow().get(id).cloned();
            let Some(kind) = kind else {
                return Err(AppError::new("Unknown Channel"));
            };
            Ok((kind != "missing").then(|| {
                Rc::new(FakeChannel {
                    world: self.0.clone(),
                    id: id.to_owned(),
                    kind,
                }) as Rc<dyn TextChannel>
            }))
        })
    }

    fn put_commands<'a>(
        &'a self,
        token: &'a str,
        application_id: &'a str,
        guild_id: Option<&'a str>,
        body: Value,
    ) -> Call<'a> {
        log(format!("rest 10 {token}"));
        let route = match guild_id {
            Some(guild) => format!("/applications/{application_id}/guilds/{guild}/commands"),
            None => format!("/applications/{application_id}/commands"),
        };
        log(format!("put {route} {}", js(&body)));
        self.0.op("put".to_owned())
    }
}

pub struct FakeChannel {
    pub world: Rc<World>,
    pub id: String,
    pub kind: String,
}

impl TextChannel for FakeChannel {
    fn is_text_based(&self) -> bool {
        self.kind != "nontext"
    }
    fn has_send_typing(&self) -> bool {
        self.kind != "nontext"
    }
    fn is_thread(&self) -> bool {
        self.kind == "thread"
    }
    fn has_threads(&self) -> bool {
        self.kind == "text"
    }

    fn send(&self, message: Outgoing) -> Call<'_, Rc<dyn SentMessage>> {
        let payload = match message {
            Outgoing::Content(content) => Value::String(content),
            Outgoing::Rich(value) => value,
        };
        log(format!("send {} {}", self.id, masked(&payload)));
        let step = self.world.op(format!("send:{}", self.id));
        Box::pin(async move {
            step.await?;
            self.world.messages.set(self.world.messages.get() + 1);
            Ok(Rc::new(FakeSent {
                world: self.world.clone(),
                id: format!("m{}", self.world.messages.get()),
            }) as Rc<dyn SentMessage>)
        })
    }

    fn send_typing(&self) -> Call<'_> {
        log(format!("typing {}", self.id));
        self.world.op(format!("typing:{}", self.id))
    }

    fn create_thread(&self, name: JsString, auto_archive_duration: f64) -> Call<'_, String> {
        let options = obj([
            ("name", Value::String(name)),
            (
                "autoArchiveDuration",
                sb_replay::number(auto_archive_duration),
            ),
        ]);
        log(format!("thread {} {}", self.id, js(&options)));
        let step = self.world.op(format!("thread:{}", self.id));
        Box::pin(async move {
            step.await?;
            Ok(format!("t-{}", self.id))
        })
    }
}

struct FakeSent {
    world: Rc<World>,
    id: String,
}

impl SentMessage for FakeSent {
    fn id(&self) -> Option<String> {
        Some(self.id.clone())
    }

    fn edit<'a>(&'a self, content: JsString) -> Call<'a> {
        log(format!("edit {} {}", self.id, quoted_js(&content)));
        self.world.op(format!("edit:{}", self.id))
    }
}

/// `JSON.stringify`, with the clock's `timestamp` of an embed written as `<time>`.
pub fn masked(value: &Value) -> String {
    let mut text = js(value);
    if let Some(at) = text.find("\"timestamp\":\"") {
        let from = at + "\"timestamp\":\"".len();
        if let Some(length) = text[from..].find('"') {
            text.replace_range(from..from + length, "<time>");
        }
    }
    text
}

pub struct FakeMessage {
    pub world: Rc<World>,
    pub id: String,
    pub channel: String,
    pub text_based: bool,
    pub typing: bool,
}

impl MessageActions for FakeMessage {
    fn reply(&self, content: JsString) -> Call<'_> {
        log(format!("reply {} {}", self.id, quoted_js(&content)));
        self.world.op(format!("reply:{}", self.id))
    }
    fn channel_is_text_based(&self) -> bool {
        self.text_based
    }
    fn channel_has_send_typing(&self) -> bool {
        self.typing
    }
    fn send_typing(&self) -> Call<'_> {
        log(format!("typing {}", self.channel));
        self.world.op(format!("typing:{}", self.channel))
    }
}

pub struct FakeInteraction {
    pub world: Rc<World>,
    pub id: String,
}

impl FakeInteraction {
    fn answer(&self, name: &str, payload: Option<String>) -> Call<'_> {
        let payload = payload.map(|p| format!(" {p}")).unwrap_or_default();
        log(format!("{name} {}{payload}", self.id));
        self.world.op(format!("{name}:{}", self.id))
    }
}

impl InteractionActions for FakeInteraction {
    fn reply(&self, response: Value) -> Call<'_> {
        self.answer("ireply", Some(masked(&response)))
    }
    fn defer_reply(&self) -> Call<'_> {
        self.answer("idefer", None)
    }
    fn edit_reply(&self, content: JsString) -> Call<'_> {
        self.answer("iedit", Some(quoted_js(&content)))
    }
    fn update(&self, response: Value) -> Call<'_> {
        self.answer("iupdate", Some(masked(&response)))
    }
}

pub struct FakeReaction {
    pub world: Rc<World>,
    pub partial: bool,
    pub emoji: Option<String>,
    pub message: String,
    pub channel: String,
    pub guild: Option<Rc<dyn Guild>>,
}

impl Reaction for FakeReaction {
    fn partial(&self) -> bool {
        self.partial
    }
    fn fetch(&self) -> Call<'_> {
        log(format!("reaction.fetch {}", self.message));
        self.world.op(format!("reaction.fetch:{}", self.message))
    }
    fn emoji_name(&self) -> Option<String> {
        self.emoji.clone()
    }
    fn message_id(&self) -> String {
        self.message.clone()
    }
    fn channel_id(&self) -> String {
        self.channel.clone()
    }
    fn guild(&self) -> Option<Rc<dyn Guild>> {
        self.guild.clone()
    }
}

pub struct FakeGuild {
    pub world: Rc<World>,
    pub cached: HashMap<String, Vec<String>>,
    pub members: HashMap<String, Vec<String>>,
}

impl Guild for FakeGuild {
    fn cached_member(&self, user_id: &str) -> Option<Vec<String>> {
        self.cached.get(user_id).cloned()
    }
    fn fetch_member<'a>(&'a self, user_id: &'a str) -> Call<'a, Vec<String>> {
        log(format!("member {user_id}"));
        let step = self.world.op(format!("member:{user_id}"));
        Box::pin(async move {
            step.await?;
            self.members
                .get(user_id)
                .cloned()
                .ok_or_else(|| AppError::new("Unknown Member"))
        })
    }
}

pub fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    Some(
        value?
            .as_array()?
            .iter()
            .map(|v| v.as_str().unwrap().to_string_lossy())
            .collect(),
    )
}

pub fn object_of(value: Option<&Value>) -> Object {
    match value {
        Some(Value::Object(object)) => object.clone(),
        _ => Object::new(),
    }
}
