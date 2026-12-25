//! The artifact inherits its source instinct's reach: whose guidance it is.

use sb_contracts::learning::types::{
    Instinct, RuntimeArtifact, RuntimeArtifactOwnerScope, ScopeType,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Ownership {
    pub owner_scope: RuntimeArtifactOwnerScope,
    pub owner_user_id: Option<String>,
}

impl Ownership {
    fn scope(owner_scope: RuntimeArtifactOwnerScope) -> Self {
        Ownership {
            owner_scope,
            owner_user_id: None,
        }
    }
}

/// A user-scoped instinct with a recorded owner makes a private artifact, one without an owner
/// an artifact that reaches nobody; anything else is public.
pub fn runtime_artifact_ownership_of(instinct: &Instinct) -> Ownership {
    if instinct.scope_type != Some(ScopeType::User) {
        return Ownership::scope(RuntimeArtifactOwnerScope::Public);
    }
    match instinct
        .user_id
        .as_deref()
        .map(sb_js::trim)
        .filter(|owner| !owner.is_empty())
    {
        Some(owner) => Ownership {
            owner_scope: RuntimeArtifactOwnerScope::User,
            owner_user_id: Some(owner.to_owned()),
        },
        None => Ownership::scope(RuntimeArtifactOwnerScope::Unknown),
    }
}

/// May `user_id` be shown this artifact's guidance?
pub fn runtime_artifact_visible_to(artifact: &RuntimeArtifact, user_id: Option<&str>) -> bool {
    match &artifact.owner_scope {
        Some(RuntimeArtifactOwnerScope::Public) => true,
        Some(RuntimeArtifactOwnerScope::User) => {
            let asking = user_id.map(sb_js::trim).filter(|u| !u.is_empty());
            asking.is_some() && artifact.owner_user_id.as_deref() == asking
        }
        _ => false,
    }
}

/// The ownership of an artifact that is made again: its reach never widens silently.
pub(super) fn merge_ownership(
    existing: Option<&RuntimeArtifact>,
    incoming: Ownership,
) -> Ownership {
    let Some((existing, scope)) =
        existing.and_then(|e| e.owner_scope.as_ref().map(|scope| (e, scope)))
    else {
        return incoming;
    };
    let same_owner = existing.owner_user_id == incoming.owner_user_id;
    if (*scope == incoming.owner_scope && same_owner) || *scope == RuntimeArtifactOwnerScope::Public
    {
        return incoming;
    }
    Ownership::scope(RuntimeArtifactOwnerScope::Unknown)
}
