//! What `discord.js` keeps of the gateway's dispatches and of REST's answers, as far as the
//! channel can tell.

use std::collections::{HashMap, VecDeque};

use sb_js::json::Value;

use super::raw::{flag, list, number, text, texts};

/// `MessageManager`'s default limit for a channel.
const MESSAGES_KEPT: usize = 200;

/// `ChannelType`s whose class has messages.
pub(super) fn text_based(kind: f64) -> bool {
    [0.0, 1.0, 2.0, 3.0, 5.0, 10.0, 11.0, 12.0, 13.0].contains(&kind)
}

pub(super) fn is_thread(kind: f64) -> bool {
    [10.0, 11.0, 12.0].contains(&kind)
}

pub(super) fn has_threads(kind: f64) -> bool {
    [0.0, 5.0, 15.0, 16.0].contains(&kind)
}

/// The types `createChannel` has a class for in a guild.
fn of_a_guild(kind: f64) -> bool {
    kind == 4.0
        || kind == 14.0
        || (kind != 1.0 && kind != 3.0 && text_based(kind))
        || has_threads(kind)
}

/// `channel.partial`: a direct channel whose last message was never told.
fn told_last_message(data: &Value) -> bool {
    data.get("last_message_id").is_some()
}

struct Message {
    id: String,
    /// `!message.partial`.
    whole: bool,
}

struct Channel {
    kind: f64,
    guild_id: Option<String>,
    parent_id: Option<String>,
    /// `channel.threads.cache`.
    threads: Vec<String>,
    archived: bool,
    partial: bool,
    messages: VecDeque<Message>,
}

#[derive(Default)]
struct Guild {
    available: bool,
    roles: Vec<String>,
    /// The raw role ids of the cached members.
    members: HashMap<String, Vec<String>>,
}

#[derive(Default)]
pub(super) struct Cache {
    guilds: HashMap<String, Guild>,
    channels: HashMap<String, Channel>,
    users: HashMap<String, User>,
}

#[derive(Default)]
struct User {
    bot: bool,
    username: Option<String>,
    discriminator: Option<String>,
}

impl Cache {
    /// The `ChannelType` of a channel that is kept.
    pub(super) fn channel(&self, id: &str) -> Option<f64> {
        self.channels.get(id).map(|c| c.kind)
    }

    /// The same, for `channels.fetch`, which asks again for a partial channel.
    pub(super) fn whole_channel(&self, id: &str) -> Option<f64> {
        let channel = self.channels.get(id).filter(|c| !c.partial);
        channel.map(|c| c.kind)
    }

    pub(super) fn guild_of(&self, channel_id: &str) -> Option<String> {
        self.channels.get(channel_id)?.guild_id.clone()
    }

    pub(super) fn has_guild(&self, id: &str) -> bool {
        self.guilds.contains_key(id)
    }

    /// `channels._add`: the channel's type, or nothing where `createChannel` makes nothing of it.
    pub(super) fn put_channel(&mut self, data: &Value, guild_id: Option<&str>) -> Option<f64> {
        let id = text(data, "id")?;
        for recipient in list(data, "recipients") {
            if recipient.get("username").is_some() {
                self.put_user(recipient);
            }
        }
        let archived = data
            .get("thread_metadata")
            .filter(|m| m.get("archived").is_some())
            .map(|m| flag(m, "archived"));
        if let Some(channel) = self.channels.get_mut(&id) {
            channel.partial &= !told_last_message(data);
            channel.archived = archived.unwrap_or(channel.archived);
            return Some(channel.kind);
        }
        let given = number(data, "type");
        let guild_id = guild_id
            .map(str::to_owned)
            .or_else(|| text(data, "guild_id"));
        let kind = match &guild_id {
            None if given == Some(3.0) => 3.0,
            None if given == Some(1.0) || data.get("recipients").is_some() => 1.0,
            None => return None,
            Some(guild) => given.filter(|k| of_a_guild(*k) && self.has_guild(guild))?,
        };
        let parent_id = text(data, "parent_id");
        if is_thread(kind)
            && let Some(parent) = parent_id.as_ref().and_then(|p| self.channels.get_mut(p))
            && has_threads(parent.kind)
        {
            parent.threads.push(id.clone());
        }
        let channel = Channel {
            kind,
            guild_id,
            parent_id,
            threads: Vec::new(),
            archived: archived.unwrap_or(false),
            partial: kind == 1.0 && !told_last_message(data),
            messages: VecDeque::new(),
        };
        self.channels.insert(id, channel);
        Some(kind)
    }

    /// `channels._remove`.
    fn remove_channel(&mut self, id: &str) {
        let Some(channel) = self.channels.remove(id) else {
            return;
        };
        if let Some(parent) = channel.parent_id.and_then(|p| self.channels.get_mut(&p)) {
            parent.threads.retain(|t| t != id);
        }
        for thread in channel.threads {
            self.channels.remove(&thread);
        }
    }

    /// `CHANNEL_UPDATE`: a channel of another type is another channel.
    fn update_channel(&mut self, data: &Value) {
        let id = text(data, "id").unwrap_or_default();
        let old = self.channels.get(&id).map(|c| c.kind);
        if old.is_none() || old == number(data, "type") {
            self.put_channel(data, None);
            return;
        }
        let Some(old) = self.channels.remove(&id) else {
            return;
        };
        if self.put_channel(data, old.guild_id.as_deref()).is_some()
            && let Some(new) = self.channels.get_mut(&id)
            && text_based(old.kind)
            && text_based(new.kind)
        {
            new.messages = old.messages;
        }
    }

    /// `THREAD_LIST_SYNC`: the threads that go on, in place of those that were known.
    fn sync_threads(&mut self, data: &Value) {
        let Some(guild) = text(data, "guild_id").filter(|g| self.has_guild(g)) else {
            return;
        };
        let parents = match data.get("channel_ids") {
            Some(Value::Array(_)) => texts(data, "channel_ids"),
            _ => {
                let of = |c: &Channel| c.guild_id.as_deref() == Some(guild.as_str());
                let of_guild = self.channels.iter().filter(|(_, c)| of(c));
                of_guild.map(|(id, _)| id.clone()).collect()
            }
        };
        for parent in parents {
            let threads = self.channels.get(&parent).map(|c| c.threads.clone());
            for thread in threads.unwrap_or_default() {
                if self.channels.get(&thread).is_some_and(|t| !t.archived) {
                    self.remove_channel(&thread);
                }
            }
        }
        for thread in list(data, "threads") {
            self.put_channel(thread, None);
        }
    }

    /// `guilds._add`.
    pub(super) fn put_guild(&mut self, data: &Value) {
        let Some(id) = text(data, "id") else {
            return;
        };
        let new = !self.has_guild(&id);
        let guild = self.guilds.entry(id.clone()).or_default();
        guild.available = !flag(data, "unavailable") && (!new || data.get("channels").is_some());
        if data.get("roles").is_some() {
            let roles = list(data, "roles").iter();
            guild.roles = roles.filter_map(|r| text(r, "id")).collect();
        }
        if data.get("members").is_some() {
            guild.members.clear();
        }
        for channel in list(data, "channels").iter().chain(list(data, "threads")) {
            self.put_channel(channel, Some(&id));
        }
        for member in list(data, "members") {
            self.put_member(&id, member, None);
        }
    }

    /// `guild.members._add`. `user` is for a member that comes without its user.
    pub(super) fn put_member(&mut self, guild_id: &str, member: &Value, user: Option<&Value>) {
        let Some(user) = member.get("user").or(user) else {
            return;
        };
        let Some(id) = text(user, "id").filter(|_| self.has_guild(guild_id)) else {
            return;
        };
        self.put_user(user);
        if let Some(guild) = self.guilds.get_mut(guild_id) {
            let roles = guild.members.entry(id).or_default();
            if member.get("roles").is_some() {
                *roles = texts(member, "roles");
            }
        }
    }

    pub(super) fn put_user(&mut self, user: &Value) {
        if let Some(id) = text(user, "id") {
            let kept = self.users.entry(id).or_default();
            if user.get("bot").is_some() {
                kept.bot = flag(user, "bot");
            }
            kept.username = text(user, "username").or(kept.username.take());
            kept.discriminator = text(user, "discriminator").or(kept.discriminator.take());
        }
    }

    /// `user.bot` of a user that is known.
    pub(super) fn user_bot(&self, id: &str) -> Option<bool> {
        self.users.get(id).map(|u| u.bot)
    }

    /// `user.tag`.
    pub(super) fn user_tag(&self, id: &str) -> Option<String> {
        let user = self.users.get(id)?;
        let name = user.username.clone()?;
        Some(match user.discriminator.as_deref() {
            Some("0" | "0000") | None => name,
            Some(discriminator) => format!("{name}#{discriminator}"),
        })
    }

    /// The ids of `member.roles.cache`: `@everyone`, then those of the member's that the guild has.
    pub(super) fn member_roles(&self, guild_id: &str, user_id: &str) -> Option<Vec<String>> {
        let guild = self.guilds.get(guild_id)?;
        let mut roles = vec![guild_id.to_owned()];
        for role in guild.members.get(user_id)? {
            if guild.roles.contains(role) && !roles.contains(role) {
                roles.push(role.clone());
            }
        }
        Some(roles)
    }

    fn keep(&mut self, channel_id: &str, id: &str, whole: bool) {
        let Some(channel) = self.channels.get_mut(channel_id) else {
            return;
        };
        if let Some(kept) = channel.messages.iter_mut().find(|m| m.id == id) {
            kept.whole |= whole;
            return;
        }
        if channel.messages.len() == MESSAGES_KEPT {
            channel.messages.pop_front();
        }
        channel.messages.push_back(Message {
            id: id.to_owned(),
            whole,
        });
    }

    /// `channel.messages._add(data)`, with the people it names.
    pub(super) fn put_message(&mut self, channel_id: &str, data: &Value) {
        let Some(id) = text(data, "id") else {
            return;
        };
        let author = data.get("author");
        let whole = author.is_some() && data.get("content").and_then(Value::as_str).is_some();
        self.keep(channel_id, &id, whole);
        let guild = text(data, "guild_id").or_else(|| self.guild_of(channel_id));
        if let Some(author) = author
            && text(data, "webhook_id").is_none()
        {
            self.put_user(author);
        }
        if let (Some(guild), Some(member)) = (&guild, data.get("member")) {
            self.put_member(guild, member, author);
        }
        for mention in list(data, "mentions") {
            self.put_user(mention);
            if let (Some(guild), Some(member)) = (&guild, mention.get("member")) {
                self.put_member(guild, member, Some(mention));
            }
        }
        if let Some(referenced @ Value::Object(_)) = data.get("referenced_message") {
            self.put_message(channel_id, referenced);
        }
    }

    /// `channel.lastMessageId` is set, which makes a direct channel whole.
    pub(super) fn told_message(&mut self, channel_id: &str) {
        if let Some(channel) = self.channels.get_mut(channel_id) {
            channel.partial = false;
        }
    }

    /// Whether a message is kept, and whole.
    pub(super) fn message(&self, channel_id: &str, id: &str) -> Option<bool> {
        let kept = &self.channels.get(channel_id)?.messages;
        kept.iter().find(|m| m.id == id).map(|m| m.whole)
    }

    /// `getMessage` with `Partials.Message`: whether the message is whole. A message that is not
    /// known is kept as a partial one.
    pub(super) fn meet_message(&mut self, channel_id: &str, id: &str) -> bool {
        self.keep(channel_id, id, false);
        self.message(channel_id, id).unwrap_or(false)
    }

    fn forget_messages(&mut self, channel_id: &str, ids: &[String]) {
        if let Some(channel) = self.channels.get_mut(channel_id) {
            channel.messages.retain(|m| !ids.contains(&m.id));
        }
    }

    /// The dispatches that only change what is kept.
    pub(super) fn apply(&mut self, name: &str, data: &Value) {
        let id = text(data, "id").unwrap_or_default();
        let guild = text(data, "guild_id").and_then(|g| self.guilds.get_mut(&g));
        match name {
            "GUILD_CREATE" => {
                let known = self.guilds.get(&id);
                if known.is_none_or(|g| !g.available && !flag(data, "unavailable")) {
                    self.put_guild(data);
                }
            }
            "GUILD_DELETE" if flag(data, "unavailable") => {
                if let Some(guild) = self.guilds.get_mut(&id) {
                    guild.available = false;
                }
            }
            "GUILD_DELETE" => {
                self.guilds.remove(&id);
                let of = |c: &Channel| c.guild_id.as_deref() == Some(id.as_str());
                self.channels.retain(|_, c| !of(c));
            }
            "CHANNEL_CREATE" | "THREAD_CREATE" => {
                self.put_channel(data, None);
            }
            "CHANNEL_UPDATE" | "THREAD_UPDATE" => self.update_channel(data),
            "CHANNEL_DELETE" | "THREAD_DELETE" => self.remove_channel(&id),
            "THREAD_LIST_SYNC" => self.sync_threads(data),
            "GUILD_ROLE_CREATE" => {
                if let (Some(guild), Some(role)) = (guild, data.get("role")) {
                    guild.roles.extend(text(role, "id"));
                }
            }
            "GUILD_ROLE_DELETE" => {
                if let (Some(guild), Some(role)) = (guild, text(data, "role_id")) {
                    guild.roles.retain(|r| *r != role);
                }
            }
            _ => self.apply_to_messages(name, data, &id),
        }
    }

    fn apply_to_messages(&mut self, name: &str, data: &Value, id: &str) {
        let Some(channel) = text(data, "channel_id") else {
            return;
        };
        if !self.channel(&channel).is_some_and(text_based) {
            return;
        }
        let message = text(data, "message_id");
        match name {
            "MESSAGE_UPDATE" => self.put_message(&channel, data),
            "MESSAGE_DELETE" => {
                self.meet_message(&channel, id);
                self.forget_messages(&channel, &[id.to_owned()]);
            }
            "MESSAGE_DELETE_BULK" => self.forget_messages(&channel, &texts(data, "ids")),
            "MESSAGE_REACTION_REMOVE" => {
                let user = text(data, "user_id");
                if user.is_some_and(|u| self.users.contains_key(&u))
                    && let Some(message) = message
                {
                    self.meet_message(&channel, &message);
                }
            }
            "MESSAGE_REACTION_REMOVE_ALL" | "MESSAGE_REACTION_REMOVE_EMOJI" => {
                if let Some(message) = message {
                    self.meet_message(&channel, &message);
                }
            }
            _ => {}
        }
    }
}
