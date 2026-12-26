//! The stand-ins for discord.js that the replayed scenarios and the ported tests share: the same
//! ones `rust/fixtures/sb-channels/W3-CH2/record.ts` puts before the original.
#![allow(clippy::unwrap_used, clippy::string_slice, dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_channels::channels::discord::bot::client::Reaction;
use sb_channels::channels::discord::bot::client::*;
use sb_channels::channels::discord::bot::{
    DiscordChannel, DiscordDeps, DiscordOptions, Media, ProcessMedia,
};
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::{AppError, ErrorClass, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_net::utils::media_processor::{DownloadedMedia, MediaValidationResult};
use sb_rt::yield_now;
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

type Listener = Rc<dyn Fn(ClientEvent)>;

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
    listener: RefCell<Option<Listener>>,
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
            // The stand-in awaits its plan, so no answer is there at the call.
            yield_now().await;
            match step {
                Some(Step::Fail(error)) => Err(error),
                Some(Step::Hang) => match held {
                    Some(held) => {
                        let released = held.await;
                        // The stand-in returns the wait: its own promise settles from it, and
                        // is then awaited.
                        yield_now().await;
                        released.map_err(AppError::new)
                    }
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
            // As the recorder pins it.
            uptime: Rc::new(|| 0.0),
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
        let from = at + sb_js::len16("\"timestamp\":\"");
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

// ─── the ported tests ────────────────────────────────────────────────────────

/// Runs a test of the original on the spine, with timers that do not wait.
pub fn run_test<F: std::future::Future<Output = ()> + 'static>(test: F) {
    reset_events();
    let hooks = sb_rt::Hooks {
        rejection: Box::new(|_, thrown| log(format!("unhandled {}", thrown.0))),
        uncaught: Box::new(|thrown| panic!("uncaught {}", thrown.0)),
    };
    let ended = Rc::new(Cell::new(false));
    let done = ended.clone();
    sb_rt::run_with(hooks, async move {
        sb_rt::use_virtual_time();
        test.await;
        done.set(true);
    })
    .unwrap();
    assert!(ended.get(), "the test did not end");
}

/// Everything that is ready has run.
pub async fn turns() {
    for _ in 0..10 {
        sb_rt::set_immediate().await;
    }
}

pub async fn pass(ms: f64) {
    turns().await;
    sb_rt::sleep(ms).await;
    turns().await;
}

/// A world with these channels (`id`, kind); everyone's sends succeed unless planned otherwise.
pub fn world(channels: &[(&str, &str)]) -> Rc<World> {
    let world = World::new(&Value::Object(Object::new()));
    for (id, kind) in channels {
        world
            .channels
            .borrow_mut()
            .insert((*id).to_owned(), (*kind).to_owned());
    }
    world
}

pub fn allow(ids: &[&str], roles: &[&str]) -> AuthManager {
    let set = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect();
    AuthManager::new(
        &[],
        AuthOptions {
            allowed_discord_ids: set(ids),
            allowed_discord_roles: set(roles),
        },
    )
}

/// `new DiscordChannel("fake-token", auth, { guildId: "guild123" })`.
pub fn channel(
    world: &Rc<World>,
    auth: AuthManager,
    media: Option<Rc<dyn Media>>,
) -> DiscordChannel {
    let options = DiscordOptions {
        guild_id: Some("guild123".to_owned()),
        slash_commands: Vec::new(),
    };
    DiscordChannel::new("fake-token", auth, options, world.deps(media))
}

/// The lines of the stand-in's calls, without the logger's.
pub fn calls() -> Vec<String> {
    events()
        .into_iter()
        .filter(|line| !line.starts_with("log ") && !line.starts_with("new "))
        .collect()
}

pub fn calls_of(what: &str) -> Vec<String> {
    let lead = format!("{what} ");
    calls()
        .into_iter()
        .filter(|line| line.starts_with(&lead))
        .collect()
}

/// A handler that keeps what it is given.
pub fn keeping(bot: &DiscordChannel) -> Rc<RefCell<Vec<IncomingMessage>>> {
    let kept: Rc<RefCell<Vec<IncomingMessage>>> = Rc::default();
    let into = kept.clone();
    bot.on_message(Rc::new(move |message| {
        into.borrow_mut().push(message);
        Box::pin(async { Ok(()) })
    }));
    kept
}

pub fn attached(name: Option<&str>, url: &str, mime: Option<&str>, size: f64) -> MessageAttachment {
    MessageAttachment {
        name: name.map(str::to_owned),
        content_type: mime.map(str::to_owned),
        url: url.to_owned(),
        size,
    }
}

/// `messageCreate` in channel `ch1`.
pub fn say(
    world: &Rc<World>,
    author: &str,
    roles: Option<&[&str]>,
    content: &str,
    attachments: Vec<MessageAttachment>,
) {
    world.emit(ClientEvent::Message(Rc::new(DiscordMessage {
        author_bot: false,
        author_id: author.to_owned(),
        member_roles: roles.map(|r| r.iter().map(|s| (*s).to_owned()).collect()),
        content: content.into(),
        channel_id: "ch1".to_owned(),
        attachments,
        reference_message_id: None,
        created_at: 0.0,
        actions: Rc::new(FakeMessage {
            world: world.clone(),
            id: "in1".to_owned(),
            channel: "ch1".to_owned(),
            text_based: true,
            typing: true,
        }),
    })));
}

pub fn interact(
    world: &Rc<World>,
    channel: &str,
    user: &str,
    roles: Option<&[&str]>,
    kind: InteractionKind,
) {
    world.emit(ClientEvent::Interaction(Rc::new(DiscordInteraction {
        id: "interaction-1".to_owned(),
        channel_id: channel.to_owned(),
        user_id: user.to_owned(),
        member_roles: roles.map(|r| r.iter().map(|s| (*s).to_owned()).collect()),
        kind,
        actions: Rc::new(FakeInteraction {
            world: world.clone(),
            id: "i1".to_owned(),
        }),
    })));
}

/// `/ask question:<question>`.
pub fn ask(question: &str) -> InteractionKind {
    InteractionKind::ChatInput {
        command_name: "ask".to_owned(),
        options: vec![CommandOption {
            name: "question".to_owned(),
            kind: 3.0,
            value: text(question),
        }],
    }
}

/// The downloads answer, and the validation takes everything.
pub struct Permissive(pub Rc<World>);

impl Media for Permissive {
    fn mime_to_attachment_type(&self, mime_type: Option<&str>) -> String {
        FakeMedia(self.0.clone()).mime_to_attachment_type(mime_type)
    }
    fn validate_media_attachment(
        &self,
        _mime_type: Option<&str>,
        _size: f64,
        _attachment_type: &str,
    ) -> MediaValidationResult {
        MediaValidationResult {
            valid: true,
            reason: None,
        }
    }
    fn download_media<'a>(
        &'a self,
        url: &'a str,
    ) -> LocalFuture<'a, Result<Option<DownloadedMedia>, AppError>> {
        let world = self.0.clone();
        Box::pin(async move { FakeMedia(world).download_media(url).await })
    }
    fn validate_magic_bytes(&self, _data: &[u8], _mime_type: &str) -> Result<bool, AppError> {
        Ok(true)
    }
}

/// The meta of each line logged with this message, read from the logger's ring: another test of
/// the same binary writes there too.
pub fn logged(message: &str) -> Vec<String> {
    sb_log::get_log_ring_buffer()
        .iter()
        .filter(|e| e.message.to_string_lossy() == message)
        .map(|e| {
            e.meta
                .as_ref()
                .map(|m| js(&Value::Object(m.clone())))
                .unwrap_or_default()
        })
        .collect()
}
