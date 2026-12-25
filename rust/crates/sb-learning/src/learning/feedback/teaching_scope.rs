//! `learning/feedback/teaching-scope.ts`: who may teach a rule that applies to everybody.

use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::learning::types::ScopeType;
use sb_security::channels::web::authz::model::{
    AccessRequest, InstanceActor, InstanceSurface, decide_instance_access, instance_role_of,
};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityState, instance_identity_state,
};

/// The scope a teaching is stored under: what its wording asked for when that is the teacher's own
/// scope or the teacher may configure the instance, otherwise the teacher's own. Asked lazily.
pub fn authorized_teaching_scope(
    requested: Option<ScopeType>,
    may_teach_for_everyone: impl FnOnce() -> bool,
) -> ScopeType {
    let scope = requested.unwrap_or(ScopeType::User);
    if scope == ScopeType::User || may_teach_for_everyone() {
        scope
    } else {
        ScopeType::User
    }
}

fn allowed(actor: &InstanceActor, instance: &InstanceFacts) -> bool {
    decide_instance_access(&AccessRequest {
        surface: InstanceSurface::SetupWrite,
        actor,
        resource: None,
        instance,
        what: None,
    })
    .allowed
}

/// May `user_id` store learning that reaches every identity on this instance? An unreadable
/// identity store is "no".
pub fn may_teach_for_everyone(user_id: Option<&str>) -> bool {
    let store = match instance_identity_state() {
        InstanceIdentityState::Unavailable { .. } => return false,
        InstanceIdentityState::None { .. } => {
            return allowed(
                &InstanceActor {
                    role: InstanceRole::Unidentified,
                    profile_id: None,
                    chat_id: None,
                },
                &InstanceFacts {
                    shared: false,
                    owner_profile_id: None,
                },
            );
        }
        InstanceIdentityState::Store(store) => store,
    };

    let Ok(owner) = store.owner_profile_id() else {
        return false;
    };
    let Ok(count) = store.count() else {
        return false;
    };
    let facts = InstanceFacts {
        shared: count > 1.0,
        owner_profile_id: owner,
    };
    let profile_id = user_id.map(sb_js::trim).filter(|id| !id.is_empty());
    let mut failed = false;
    let role = instance_role_of(profile_id, &facts, |candidate| match store.has(candidate) {
        Ok(has) => has,
        Err(_) => {
            failed = true;
            false
        }
    });
    if failed {
        return false;
    }
    let actor = InstanceActor {
        role,
        profile_id: profile_id
            .filter(|_| role != InstanceRole::Unidentified)
            .map(str::to_owned),
        chat_id: None,
    };
    allowed(&actor, &facts)
}
