//! What `discord.js` keeps of the gateway's dispatches, as far as the channel can tell.

use std::collections::{HashMap, HashSet, VecDeque};

use sb_js::json::Value;

use super::raw::{flag, list, number, text, texts};

/// `MessageManager`'s default limit for a channel.
const MESSAGES_KEPT: usize = 200;

struct Channel {
    kind: f64,
    guild_id: Option<String>,
}

#[derive(Default)]
struct Guild {
    /// In the order the role cache has them.
    roles: Vec<String>,
    /// The raw role ids of the cached members.
    members: HashMap<String, Vec<String>>,
}

#[derive(Default)]
pub(super) struct Cache {
    guilds: HashMap<String, Guild>,
    channels: HashMap<String, Channel>,
    users: HashSet<String>,
    messages: HashMap<String, VecDeque<String>>,
}

impl Cache {
    /// The `ChannelType` of a channel that is kept.
    pub(super) fn channel(&self, id: &str) -> Option<f64> {
        self.channels.get(id).map(|c| c.kind)
    }

    pub(super) fn has_guild(&self, id: &str) -> bool {
        self.guilds.contains_key(id)
    }

    /// A channel a guild's payload or REST gave. A guild channel of a guild that is not cached
    /// makes no channel.
    pub(super) fn put_channel(&mut self, data: &Value, guild_id: Option<&str>) -> bool {
        let (Some(id), Some(kind)) = (text(data, "id"), number(data, "type")) else {
            return false;
        };
        let guild_id = guild_id
            .map(str::to_owned)
            .or_else(|| text(data, "guild_id"));
        if guild_id.as_deref().is_some_and(|g| !self.has_guild(g)) {
            return false;
        }
        self.channels.insert(id, Channel { kind, guild_id });
        true
    }

    pub(super) fn put_guild(&mut self, data: &Value) {
        let Some(id) = text(data, "id") else {
            return;
        };
        if flag(data, "unavailable") {
            return;
        }
        let guild = self.guilds.entry(id.clone()).or_default();
        guild.roles = list(data, "roles")
            .iter()
            .filter_map(|r| text(r, "id"))
            .collect();
        for member in list(data, "members") {
            self.put_member(&id, member, None);
        }
        for channel in list(data, "channels").iter().chain(list(data, "threads")) {
            self.put_channel(channel, Some(&id));
        }
    }

    /// `user_id` is for a member that comes without its user.
    pub(super) fn put_member(&mut self, guild_id: &str, member: &Value, user_id: Option<&str>) {
        let user = member.get("user").and_then(|u| text(u, "id"));
        let Some(user) = user.or_else(|| user_id.map(str::to_owned)) else {
            return;
        };
        self.users.insert(user.clone());
        if let Some(guild) = self.guilds.get_mut(guild_id) {
            guild.members.insert(user, texts(member, "roles"));
        }
    }

    pub(super) fn put_user(&mut self, id: &str) {
        self.users.insert(id.to_owned());
    }

    pub(super) fn has_user(&self, id: &str) -> bool {
        self.users.contains(id)
    }

    /// The ids of `member.roles.cache`: the guild's roles that the member has, and `@everyone`.
    pub(super) fn roles_of(&self, guild_id: &str, raw: &[String]) -> Option<Vec<String>> {
        let guild = self.guilds.get(guild_id)?;
        let has = |role: &&String| role.as_str() == guild_id || raw.contains(role);
        Some(guild.roles.iter().filter(has).cloned().collect())
    }

    pub(super) fn member_roles(&self, guild_id: &str, user_id: &str) -> Option<Vec<String>> {
        let raw = self.guilds.get(guild_id)?.members.get(user_id)?;
        self.roles_of(guild_id, raw)
    }

    pub(super) fn put_message(&mut self, channel_id: &str, id: &str) {
        let kept = self.messages.entry(channel_id.to_owned()).or_default();
        if kept.iter().any(|m| m == id) {
            return;
        }
        if kept.len() == MESSAGES_KEPT {
            kept.pop_front();
        }
        kept.push_back(id.to_owned());
    }

    pub(super) fn has_message(&self, channel_id: &str, id: &str) -> bool {
        let kept = self.messages.get(channel_id);
        kept.is_some_and(|k| k.iter().any(|m| m == id))
    }

    /// The dispatches that only change what is kept.
    pub(super) fn apply(&mut self, name: &str, data: &Value) {
        let guild_id = text(data, "guild_id");
        match name {
            "GUILD_CREATE" => self.put_guild(data),
            "GUILD_DELETE" if !flag(data, "unavailable") => {
                if let Some(id) = text(data, "id") {
                    self.guilds.remove(&id);
                    self.channels
                        .retain(|_, c| c.guild_id.as_deref() != Some(id.as_str()));
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
                self.put_channel(data, None);
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(id) = text(data, "id") {
                    self.channels.remove(&id);
                    self.messages.remove(&id);
                }
            }
            "GUILD_ROLE_CREATE" => {
                let role = data.get("role").and_then(|r| text(r, "id"));
                if let (Some(guild), Some(role)) =
                    (guild_id.and_then(|g| self.guilds.get_mut(&g)), role)
                    && !guild.roles.contains(&role)
                {
                    guild.roles.push(role);
                }
            }
            "GUILD_ROLE_DELETE" => {
                if let (Some(guild), Some(role)) = (
                    guild_id.and_then(|g| self.guilds.get_mut(&g)),
                    text(data, "role_id"),
                ) {
                    guild.roles.retain(|r| *r != role);
                }
            }
            "GUILD_MEMBER_ADD" | "GUILD_MEMBER_UPDATE" => {
                if let Some(guild) = guild_id {
                    self.put_member(&guild, data, None);
                }
            }
            "GUILD_MEMBER_REMOVE" => {
                let user = data.get("user").and_then(|u| text(u, "id"));
                if let (Some(guild), Some(user)) =
                    (guild_id.and_then(|g| self.guilds.get_mut(&g)), user)
                {
                    guild.members.remove(&user);
                }
            }
            "MESSAGE_DELETE" => {
                let channel = text(data, "channel_id");
                if let (Some(channel), Some(id)) = (channel, text(data, "id"))
                    && let Some(kept) = self.messages.get_mut(&channel)
                {
                    kept.retain(|m| *m != id);
                }
            }
            _ => {}
        }
    }
}
