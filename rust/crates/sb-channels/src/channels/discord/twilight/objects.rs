//! The objects the events and `channels.fetch` carry.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::Shared;
use super::cache::{Cache, has_threads, is_thread, text_based};
use super::gateway::created_at;
use super::raw::{flag, list, number, object, string, text, texts};
use super::rest::Auth;
use crate::channels::discord::bot::client::{
    Call, ClientEvent, CommandOption, DiscordInteraction, DiscordMessage, Guild,
    InteractionActions, InteractionKind, MessageActions, MessageAttachment, Outgoing, Reaction,
    SentMessage, TextChannel,
};

/// `MessagePayload.resolveBody()`, in its order of members.
fn payload(shared: &Shared, content: Option<&JsString>, rich: Option<&Value>) -> Object {
    let mut body = Object::new();
    let content = content
        .cloned()
        .map(Value::String)
        .or_else(|| rich.and_then(|r| r.get("content")).cloned());
    if let Some(content) = content {
        body.insert("content", content);
    }
    body.insert("tts", Value::Bool(false));
    body.insert("enforce_nonce", Value::Bool(false));
    for key in ["embeds", "components"] {
        if let Some(value) = rich.and_then(|r| r.get(key)) {
            body.insert(key, value.clone());
        }
    }
    body.insert("allowed_mentions", shared.allowed_mentions());
    body
}

/// Sends a message and keeps it, giving its id.
async fn create_message(
    shared: &Rc<Shared>,
    channel_id: &str,
    body: Object,
) -> Result<Option<String>, AppError> {
    let path = format!("channels/{channel_id}/messages");
    let rest = shared.rest()?;
    let body = Value::Object(body);
    let made = rest.request("POST", path, Some(&body), Auth::Token).await?;
    shared.cache.borrow_mut().put_message(channel_id, &made);
    Ok(text(&made, "id"))
}

async fn typing(shared: &Shared, channel_id: &str) -> Result<(), AppError> {
    let path = format!("channels/{channel_id}/typing");
    let rest = shared.rest()?;
    rest.request("POST", path, None, Auth::Token).await?;
    Ok(())
}

/// `client.channels.fetch(id)`: what is kept, else what the API gives.
pub(super) async fn fetch_channel(
    shared: Rc<Shared>,
    id: &str,
) -> Result<Option<Rc<dyn TextChannel>>, AppError> {
    let kept = shared.cache.borrow().whole_channel(id);
    let kind = match kept {
        Some(kind) => kind,
        None => {
            let rest = shared.rest()?;
            let path = format!("channels/{id}");
            let data = rest.request("GET", path, None, Auth::Token).await?;
            // `createChannel` makes nothing of a guild's channel whose guild it does not have.
            let Some(kind) = shared.cache.borrow_mut().put_channel(&data, None) else {
                return Ok(None);
            };
            kind
        }
    };
    let channel = Channel {
        shared,
        id: id.to_owned(),
        kind,
    };
    Ok(Some(Rc::new(channel)))
}

struct Channel {
    shared: Rc<Shared>,
    id: String,
    kind: f64,
}

impl TextChannel for Channel {
    fn is_text_based(&self) -> bool {
        text_based(self.kind)
    }

    fn has_send_typing(&self) -> bool {
        text_based(self.kind)
    }

    fn is_thread(&self) -> bool {
        is_thread(self.kind)
    }

    fn has_threads(&self) -> bool {
        has_threads(self.kind)
    }

    fn send(&self, message: Outgoing) -> Call<'_, Rc<dyn SentMessage>> {
        Box::pin(async move {
            let body = match &message {
                Outgoing::Content(content) => payload(&self.shared, Some(content), None),
                Outgoing::Rich(rich) => payload(&self.shared, None, Some(rich)),
            };
            let id = create_message(&self.shared, &self.id, body).await?;
            let sent = Sent {
                shared: self.shared.clone(),
                channel_id: self.id.clone(),
                id,
            };
            Ok(Rc::new(sent) as Rc<dyn SentMessage>)
        })
    }

    fn send_typing(&self) -> Call<'_> {
        Box::pin(typing(&self.shared, &self.id))
    }

    fn create_thread(&self, name: JsString, auto_archive_duration: f64) -> Call<'_, String> {
        Box::pin(async move {
            // An announcement thread in an announcement channel, else a public one.
            let kind = if self.kind == 5.0 { 10.0 } else { 11.0 };
            let body = object([
                ("name", Value::String(name)),
                (
                    "auto_archive_duration",
                    Value::Number(auto_archive_duration),
                ),
                ("type", Value::Number(kind)),
            ]);
            let path = format!("channels/{}/threads", self.id);
            let rest = self.shared.rest()?;
            let made = rest.request("POST", path, Some(&body), Auth::Token).await?;
            self.shared.cache.borrow_mut().put_channel(&made, None);
            Ok(text(&made, "id").unwrap_or_default())
        })
    }
}

struct Sent {
    shared: Rc<Shared>,
    channel_id: String,
    id: Option<String>,
}

impl SentMessage for Sent {
    fn id(&self) -> Option<String> {
        self.id.clone()
    }

    fn edit<'a>(&'a self, content: JsString) -> Call<'a> {
        Box::pin(async move {
            let id = self.id.as_deref().unwrap_or_default();
            let path = format!("channels/{}/messages/{id}", self.channel_id);
            let body = Value::Object(payload(&self.shared, Some(&content), None));
            let rest = self.shared.rest()?;
            let edited = rest
                .request("PATCH", path, Some(&body), Auth::Token)
                .await?;
            let mut cache = self.shared.cache.borrow_mut();
            cache.put_message(&self.channel_id, &edited);
            Ok(())
        })
    }
}

/// A received message.
struct Received {
    shared: Rc<Shared>,
    channel_id: String,
    id: String,
    kind: f64,
}

impl MessageActions for Received {
    fn reply(&self, content: JsString) -> Call<'_> {
        Box::pin(async move {
            let mut body = payload(&self.shared, Some(&content), None);
            let reference = object([
                ("message_id", string(&self.id)),
                ("fail_if_not_exists", Value::Bool(true)),
            ]);
            body.insert("message_reference", reference);
            create_message(&self.shared, &self.channel_id, body).await?;
            Ok(())
        })
    }

    fn channel_is_text_based(&self) -> bool {
        text_based(self.kind)
    }

    fn channel_has_send_typing(&self) -> bool {
        text_based(self.kind)
    }

    fn send_typing(&self) -> Call<'_> {
        Box::pin(typing(&self.shared, &self.channel_id))
    }
}

/// `getChannel` with `Partials.Channel`: the type of the channel an event is of, which is made
/// where the event tells enough of it. A channel without messages takes no part.
fn meet_channel(cache: &mut Cache, data: &Value, id: &str, kind: Option<&Value>) -> Option<f64> {
    let mut told = Object::new();
    told.insert("id", string(id));
    for (key, value) in [("guild_id", data.get("guild_id")), ("type", kind)] {
        if let Some(value) = value {
            told.insert(key, value.clone());
        }
    }
    cache
        .put_channel(&Value::Object(told), None)
        .filter(|k| text_based(*k))
}

pub(super) fn message(shared: &Rc<Shared>, data: &Value) -> Option<ClientEvent> {
    let id = text(data, "id")?;
    let channel_id = text(data, "channel_id")?;
    let author = data.get("author")?;
    let author_id = text(author, "id")?;
    let mut cache = shared.cache.borrow_mut();
    let kind = meet_channel(&mut cache, data, &channel_id, data.get("channel_type"))?;
    // A message that is known already is no news, unless it is the bot's own.
    let own = shared.user_id.borrow().as_ref() == Some(&author_id);
    match cache.message(&channel_id, &id) {
        Some(whole) if !(whole && own) => return None,
        _ => {}
    }
    cache.put_message(&channel_id, data);
    cache.told_message(&channel_id);
    let guild_id = text(data, "guild_id").or_else(|| cache.guild_of(&channel_id));
    let member_roles = guild_id.and_then(|guild| cache.member_roles(&guild, &author_id));
    let author_bot = cache.user_bot(&author_id);
    drop(cache);
    let attachments = list(data, "attachments")
        .iter()
        .map(|a| MessageAttachment {
            name: text(a, "filename"),
            content_type: text(a, "content_type"),
            url: text(a, "url").unwrap_or_default(),
            size: number(a, "size").unwrap_or_default(),
        })
        .collect();
    let reference = data.get("message_reference");
    let actions = Received {
        shared: shared.clone(),
        channel_id: channel_id.clone(),
        id: id.clone(),
        kind,
    };
    let content = data.get("content").and_then(Value::as_str);
    Some(ClientEvent::Message(Rc::new(DiscordMessage {
        author_bot: author_bot.unwrap_or_else(|| flag(author, "bot")),
        author_id,
        member_roles,
        content: content.cloned().unwrap_or_else(|| JsString::from("")),
        channel_id,
        attachments,
        reference_message_id: reference.and_then(|r| text(r, "message_id")),
        created_at: created_at(&id),
        actions: Rc::new(actions),
    })))
}

struct Interaction {
    shared: Rc<Shared>,
    id: String,
    token: String,
    application_id: String,
    deferred: Cell<bool>,
    replied: Cell<bool>,
}

impl Interaction {
    async fn callback(&self, kind: f64, data: Object) -> Result<(), AppError> {
        if self.deferred.get() || self.replied.get() {
            return Err(AppError::new(
                "The reply to this interaction has already been sent or deferred.",
            ));
        }
        let path = format!(
            "interactions/{}/{}/callback?with_response=false",
            self.id, self.token
        );
        let body = object([("type", Value::Number(kind)), ("data", Value::Object(data))]);
        let rest = self.shared.rest()?;
        rest.request("POST", path, Some(&body), Auth::Open).await?;
        Ok(())
    }
}

/// `discord.js` says on stderr, once in the life of the process, that the `ephemeral` option it
/// was given is deprecated.
fn warn_of_ephemeral() {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        sb_log::patient::console_error(&format!(
            "(node:{}) Warning: Supplying \"ephemeral\" for interaction response options is deprecated. Utilize flags instead.\n(Use `node --trace-warnings ...` to show where the warning was created)",
            std::process::id()
        ));
    });
}

impl InteractionActions for Interaction {
    fn reply(&self, response: Value) -> Call<'_> {
        Box::pin(async move {
            if response.get("ephemeral").is_some() {
                warn_of_ephemeral();
            }
            let mut data = payload(&self.shared, None, Some(&response));
            if flag(&response, "ephemeral") {
                // `MessageFlags.Ephemeral`.
                data.insert("flags", Value::Number(64.0));
            }
            self.callback(4.0, data).await?;
            self.replied.set(true);
            Ok(())
        })
    }

    fn defer_reply(&self) -> Call<'_> {
        Box::pin(async move {
            let mut data = Object::new();
            data.insert("flags", Value::Number(0.0));
            self.callback(5.0, data).await?;
            self.deferred.set(true);
            Ok(())
        })
    }

    fn edit_reply(&self, content: JsString) -> Call<'_> {
        Box::pin(async move {
            if !self.deferred.get() && !self.replied.get() {
                return Err(AppError::new(
                    "The reply to this interaction has not been sent or deferred.",
                ));
            }
            let path = format!(
                "webhooks/{}/{}/messages/%40original",
                self.application_id, self.token
            );
            let body = Value::Object(payload(&self.shared, Some(&content), None));
            let rest = self.shared.rest()?;
            let edited = rest.request("PATCH", path, Some(&body), Auth::Open).await?;
            if let Some(channel) = text(&edited, "channel_id") {
                let mut cache = self.shared.cache.borrow_mut();
                cache.put_message(&channel, &edited);
            }
            self.replied.set(true);
            Ok(())
        })
    }

    fn update(&self, response: Value) -> Call<'_> {
        Box::pin(async move {
            let data = payload(&self.shared, None, Some(&response));
            self.callback(7.0, data).await?;
            self.replied.set(true);
            Ok(())
        })
    }
}

pub(super) fn interaction(shared: &Rc<Shared>, data: &Value) -> Option<ClientEvent> {
    let id = text(data, "id")?;
    let token = text(data, "token")?;
    let member = data.get("member");
    let user = member
        .and_then(|m| m.get("user"))
        .or_else(|| data.get("user"))?;
    let user_id = text(user, "id")?;
    let mut cache = shared.cache.borrow_mut();
    let channel = data.get("channel");
    let channel_id = channel.and_then(|c| text(c, "id")).unwrap_or_default();
    let channel_kind = channel.and_then(|c| cache.put_channel(c, None));
    if number(data, "type") == Some(3.0) {
        if channel_kind.is_some_and(|k| !text_based(k)) {
            return None;
        }
        if let Some(message) = data.get("message") {
            cache.put_message(&channel_id, message);
        }
    }
    cache.put_user(user);
    let guild_id = text(data, "guild_id");
    let member_roles = member.map(|member| {
        let raw = texts(member, "roles");
        let Some(guild) = &guild_id else {
            return raw;
        };
        cache.put_member(guild, member, None);
        cache.member_roles(guild, &user_id).unwrap_or(raw)
    });
    drop(cache);
    let command = data.get("data");
    let kind = match (number(data, "type"), command) {
        // A button of a message.
        (Some(3.0), Some(d)) if number(d, "component_type") == Some(2.0) => {
            InteractionKind::Button {
                custom_id: text(d, "custom_id").unwrap_or_default(),
            }
        }
        // A chat input command.
        (Some(2.0), Some(d)) if number(d, "type") == Some(1.0) => InteractionKind::ChatInput {
            command_name: text(d, "name").unwrap_or_default(),
            options: list(d, "options")
                .iter()
                .map(|o| CommandOption {
                    name: text(o, "name").unwrap_or_default(),
                    kind: number(o, "type").unwrap_or_default(),
                    value: o.get("value").cloned().unwrap_or(Value::Null),
                })
                .collect(),
        },
        _ => InteractionKind::Other,
    };
    let actions = Interaction {
        shared: shared.clone(),
        id: id.clone(),
        token,
        application_id: text(data, "application_id").unwrap_or_default(),
        deferred: Cell::new(false),
        replied: Cell::new(false),
    };
    Some(ClientEvent::Interaction(Rc::new(DiscordInteraction {
        id,
        channel_id,
        user_id,
        member_roles,
        kind,
        actions: Rc::new(actions),
    })))
}

struct Reacted {
    shared: Rc<Shared>,
    channel_id: String,
    message_id: String,
    guild_id: Option<String>,
    emoji: Option<String>,
    partial: Cell<bool>,
}

impl Reaction for Reacted {
    fn partial(&self) -> bool {
        self.partial.get()
    }

    fn fetch(&self) -> Call<'_> {
        Box::pin(async move {
            let path = format!("channels/{}/messages/{}", self.channel_id, self.message_id);
            let rest = self.shared.rest()?;
            let message = rest.request("GET", path, None, Auth::Token).await?;
            let mut cache = self.shared.cache.borrow_mut();
            cache.put_message(&self.channel_id, &message);
            self.partial.set(false);
            Ok(())
        })
    }

    fn emoji_name(&self) -> Option<String> {
        self.emoji.clone()
    }

    fn message_id(&self) -> String {
        self.message_id.clone()
    }

    fn channel_id(&self) -> String {
        self.channel_id.clone()
    }

    fn guild(&self) -> Option<Rc<dyn Guild>> {
        let id = self.guild_id.clone()?;
        if !self.shared.cache.borrow().has_guild(&id) {
            return None;
        }
        let guild = ReactedGuild {
            shared: self.shared.clone(),
            id,
        };
        Some(Rc::new(guild))
    }
}

struct ReactedGuild {
    shared: Rc<Shared>,
    id: String,
}

impl Guild for ReactedGuild {
    fn cached_member(&self, user_id: &str) -> Option<Vec<String>> {
        let cache = self.shared.cache.borrow();
        cache.member_roles(&self.id, user_id)
    }

    fn fetch_member<'a>(&'a self, user_id: &'a str) -> Call<'a, Vec<String>> {
        Box::pin(async move {
            if let Some(roles) = self.cached_member(user_id) {
                return Ok(roles);
            }
            let path = format!("guilds/{}/members/{user_id}", self.id);
            let rest = self.shared.rest()?;
            let member = rest.request("GET", path, None, Auth::Token).await?;
            let mut cache = self.shared.cache.borrow_mut();
            cache.put_member(&self.id, &member, None);
            Ok(cache.member_roles(&self.id, user_id).unwrap_or_default())
        })
    }
}

pub(super) fn reaction(shared: &Rc<Shared>, data: &Value) -> Option<ClientEvent> {
    let user_id = text(data, "user_id")?;
    let channel_id = text(data, "channel_id")?;
    let message_id = text(data, "message_id")?;
    let emoji = data.get("emoji")?;
    let mut cache = shared.cache.borrow_mut();
    let guild_id = text(data, "guild_id");
    if let (Some(guild), Some(member)) = (&guild_id, data.get("member"))
        && let Some(user) = member.get("user")
    {
        cache.put_user(user);
        cache.put_member(guild, member, None);
    }
    // Without `Partials.User` a reaction of a user that is not known is dropped.
    let user_bot = cache.user_bot(&user_id)?;
    meet_channel(&mut cache, data, &channel_id, None)?;
    let partial = !cache.meet_message(&channel_id, &message_id);
    let guild_id = guild_id.or_else(|| cache.guild_of(&channel_id));
    drop(cache);
    let reacted = Reacted {
        shared: shared.clone(),
        channel_id,
        message_id,
        guild_id,
        emoji: text(emoji, "name"),
        partial: Cell::new(partial),
    };
    Some(ClientEvent::ReactionAdd {
        reaction: Rc::new(reacted),
        user_bot,
        user_id,
    })
}
