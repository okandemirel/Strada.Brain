//! Which person and which conversation a turn belongs to.

use sb_js::trim;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;

use crate::error::PromptError;

/// The store of cross-channel identity links.
pub trait IdentityLinkResolver {
    fn resolve_linked_identity(
        &self,
        channel_type: &str,
        channel_user_id: &str,
    ) -> Result<Option<String>, PromptError>;
}

impl IdentityLinkResolver for UserProfileStore {
    fn resolve_linked_identity(
        &self,
        channel_type: &str,
        channel_user_id: &str,
    ) -> Result<Option<String>, PromptError> {
        UserProfileStore::resolve_linked_identity(self, channel_type, channel_user_id)
            .map_err(|e| PromptError::Thrown(e.to_string()))
    }
}

pub fn resolve_conversation_scope(chat_id: &str, conversation_id: Option<&str>) -> String {
    match conversation_id.map(trim) {
        Some(id) if !id.is_empty() => id.to_owned(),
        _ => chat_id.to_owned(),
    }
}

/// The person a chat's stored conversation belongs to, or `None` when it belongs to the chat
/// alone: only a conversation the channel keyed to the person is theirs.
pub fn resolve_conversation_owner(
    user_id: Option<&str>,
    conversation_id: Option<&str>,
) -> Option<String> {
    let speaker = user_id.map(trim).filter(|s| !s.is_empty())?;
    (conversation_id.map(trim) == Some(speaker)).then(|| speaker.to_owned())
}

pub fn resolve_identity_key(
    chat_id: &str,
    user_id: Option<&str>,
    conversation_id: Option<&str>,
    profile_store: Option<&dyn IdentityLinkResolver>,
    channel_type: Option<&str>,
) -> Result<String, PromptError> {
    // Cross-channel identity resolution first.
    if let Some(store) = profile_store
        && let Some(channel) = channel_type.filter(|c| !c.is_empty())
        && let Some(user) = user_id.filter(|u| !u.is_empty())
        && let Some(unified) = store.resolve_linked_identity(channel, user)?
        && !unified.is_empty()
    {
        return Ok(unified);
    }
    Ok(match user_id.map(trim) {
        Some(user) if !user.is_empty() => user.to_owned(),
        _ => resolve_conversation_scope(chat_id, conversation_id),
    })
}
