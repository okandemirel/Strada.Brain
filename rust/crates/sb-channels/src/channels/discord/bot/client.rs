//! What the channel reaches of `discord.js`: the client, its events and the objects they carry.
//! `super::super::twilight` is the process's implementation.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;

pub type Call<'a, T = ()> = LocalFuture<'a, Result<T, AppError>>;

/// The arguments of `new Client(...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientOptions {
    /// `GatewayIntentBits`, as one bit field.
    pub intents: u64,
    /// `Partials`, by their numbers.
    pub partials: Vec<u8>,
    pub allowed_mentions: Value,
}

/// `client.user`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientUser {
    pub id: String,
    /// `user.tag`, which is `null` for a user without a name.
    pub tag: Option<String>,
}

/// The `new Client` object and the `REST` client of the command registration.
pub trait DiscordClient {
    /// Where the events go: one listener, called in the order they happen.
    fn on(&self, listener: Rc<dyn Fn(ClientEvent)>);
    fn login<'a>(&'a self, token: &'a str) -> Call<'a>;
    fn destroy(&self) -> Call<'_>;
    fn is_ready(&self) -> bool;
    fn user(&self) -> Option<ClientUser>;
    /// `client.ws.ping`.
    fn ping(&self) -> f64;
    /// `client.channels.fetch(id)`; `None` where it gives `null`.
    fn fetch_channel<'a>(&'a self, id: &'a str) -> Call<'a, Option<Rc<dyn TextChannel>>>;
    /// `rest.put(route, { body })` of the application's commands.
    fn put_commands<'a>(
        &'a self,
        token: &'a str,
        application_id: &'a str,
        guild_id: Option<&'a str>,
        body: Value,
    ) -> Call<'a>;
}

/// What `send` takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Outgoing {
    Content(JsString),
    /// `{ embeds, components }`, each as its builder's `toJSON()` gives it.
    Rich(Value),
}

/// A message the bot sent.
pub trait SentMessage {
    fn id(&self) -> Option<String>;
    fn edit<'a>(&'a self, content: JsString) -> Call<'a>;
}

/// A channel as `channels.fetch` returns it.
pub trait TextChannel {
    fn is_text_based(&self) -> bool;
    /// `"sendTyping" in channel`.
    fn has_send_typing(&self) -> bool;
    /// `channel instanceof ThreadChannel`.
    fn is_thread(&self) -> bool;
    /// Whether `channel.threads` is there.
    fn has_threads(&self) -> bool;
    fn send(&self, message: Outgoing) -> Call<'_, Rc<dyn SentMessage>>;
    fn send_typing(&self) -> Call<'_>;
    /// `channel.threads.create(...)`, giving the thread's id.
    fn create_thread(&self, name: JsString, auto_archive_duration: f64) -> Call<'_, String>;
}

/// What a received message can be asked to do.
pub trait MessageActions {
    fn reply(&self, content: JsString) -> Call<'_>;
    fn channel_is_text_based(&self) -> bool;
    fn channel_has_send_typing(&self) -> bool;
    fn send_typing(&self) -> Call<'_>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageAttachment {
    pub name: Option<String>,
    pub content_type: Option<String>,
    pub url: String,
    pub size: f64,
}

/// A `messageCreate` message.
pub struct DiscordMessage {
    pub author_bot: bool,
    pub author_id: String,
    /// The role ids of `message.member`.
    pub member_roles: Option<Vec<String>>,
    pub content: JsString,
    pub channel_id: String,
    pub attachments: Vec<MessageAttachment>,
    /// `message.reference?.messageId`.
    pub reference_message_id: Option<String>,
    /// `message.createdAt`, in milliseconds.
    pub created_at: f64,
    pub actions: Rc<dyn MessageActions>,
}

/// What an interaction can be answered with.
pub trait InteractionActions {
    fn reply(&self, response: Value) -> Call<'_>;
    fn defer_reply(&self) -> Call<'_>;
    fn edit_reply(&self, content: JsString) -> Call<'_>;
    fn update(&self, response: Value) -> Call<'_>;
}

/// One option of a chat input command, as the interaction carries it.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandOption {
    pub name: String,
    /// `ApplicationCommandOptionType`.
    pub kind: f64,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InteractionKind {
    Button {
        custom_id: String,
    },
    ChatInput {
        command_name: String,
        options: Vec<CommandOption>,
    },
    Other,
}

pub struct DiscordInteraction {
    pub id: String,
    pub channel_id: String,
    pub user_id: String,
    /// The role ids of `interaction.member`.
    pub member_roles: Option<Vec<String>>,
    pub kind: InteractionKind,
    pub actions: Rc<dyn InteractionActions>,
}

/// The guild of a reacted-to message.
pub trait Guild {
    /// The role ids of `guild.members.cache.get(userId)`.
    fn cached_member(&self, user_id: &str) -> Option<Vec<String>>;
    /// The role ids of `await guild.members.fetch(userId)`.
    fn fetch_member<'a>(&'a self, user_id: &'a str) -> Call<'a, Vec<String>>;
}

/// The reacted-to side of a `messageReactionAdd`.
pub trait Reaction {
    fn partial(&self) -> bool;
    /// `reaction.fetch()`.
    fn fetch(&self) -> Call<'_>;
    fn emoji_name(&self) -> Option<String>;
    fn message_id(&self) -> String;
    fn channel_id(&self) -> String;
    fn guild(&self) -> Option<Rc<dyn Guild>>;
}

/// The client events the channel listens for.
#[derive(Clone)]
pub enum ClientEvent {
    Ready,
    Error {
        message: String,
    },
    Warn {
        info: String,
    },
    ShardDisconnect {
        code: Option<f64>,
        shard_id: f64,
    },
    ShardReconnecting {
        shard_id: f64,
    },
    ShardResume {
        shard_id: f64,
        replayed_events: f64,
    },
    Invalidated,
    Interaction(Rc<DiscordInteraction>),
    Message(Rc<DiscordMessage>),
    ReactionAdd {
        reaction: Rc<dyn Reaction>,
        user_id: String,
        user_bot: bool,
    },
}
