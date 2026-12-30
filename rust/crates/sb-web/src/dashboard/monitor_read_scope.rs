//! `dashboard/monitor-read-scope.ts`: which monitor boards and goal trees an HTTP reader may
//! see.
//!
//! A board with no origin, or whose origin is not a web identity this instance issued, stays
//! visible. A board whose origin IS an issued identity is that identity's own, and only a
//! request proving that identity sees it (the owner included).

use std::rc::Rc;

use sb_security::channels::web::instance_access::{
    AccessRequest, InstanceActor, InstanceFacts, InstanceResource, InstanceSurface,
    decide_instance_access, instance_role_of,
};
use sb_security::channels::web::instance_authorization::{
    IncomingHttpHeaders, InstanceIdentityState, InstanceIdentityStoreView, ViewerResolution,
    error_text, instance_identity_state, verified_request_identity,
};

/// Whether a board of this origin may be read.
pub type Visible = Rc<dyn Fn(Option<&str>) -> bool>;

#[derive(Clone)]
pub enum MonitorReadScope {
    Scope(Visible),
    /// The identity state could not be read: answer 503, never guess.
    Unavailable {
        why: String,
    },
}

fn everything() -> MonitorReadScope {
    MonitorReadScope::Scope(Rc::new(|_| true))
}

/// Resolve, once per request, which board origins this caller may read.
pub fn monitor_read_scope(headers: Option<&IncomingHttpHeaders>) -> MonitorReadScope {
    let store: Rc<dyn InstanceIdentityStoreView> = match instance_identity_state() {
        InstanceIdentityState::Unavailable { why } => return MonitorReadScope::Unavailable { why },
        // No web identity was ever issued here: nobody's boards to separate.
        InstanceIdentityState::None { .. } => return everything(),
        InstanceIdentityState::Store(store) => store,
    };
    let viewer = match verified_request_identity(headers) {
        ViewerResolution::Unavailable { why } => return MonitorReadScope::Unavailable { why },
        ViewerResolution::Viewer { viewer } => viewer,
    };

    let facts = store.owner_profile_id().and_then(|owner| {
        Ok(InstanceFacts {
            shared: store.count()? > 1.0,
            owner_profile_id: owner,
        })
    });
    let facts = match facts {
        Ok(facts) => facts,
        Err(error) => {
            return MonitorReadScope::Unavailable {
                why: format!(
                    "the identity database could not be read: {}",
                    error_text(&error)
                ),
            };
        }
    };

    let actor = InstanceActor {
        // Never promote on a lookup failure: the viewer is already verified.
        role: instance_role_of(viewer.as_deref(), &facts, |candidate| {
            store.has(candidate).unwrap_or(false)
        }),
        profile_id: viewer.clone(),
        chat_id: None,
    };

    MonitorReadScope::Scope(Rc::new(move |origin| {
        let Some(scope) = origin.map(sb_js::trim).filter(|s| !s.is_empty()) else {
            return true;
        };
        if viewer.as_deref() == Some(scope) {
            return true;
        }
        // A lookup failure reads as "an issued identity", so an origin that cannot be
        // classified is withheld rather than leaked.
        let resource = InstanceResource {
            profile_id: store.has(scope).unwrap_or(true).then(|| scope.to_owned()),
            chat_id: None,
        };
        decide_instance_access(&AccessRequest {
            surface: InstanceSurface::MonitorFrames,
            actor: &actor,
            resource: Some(&resource),
            instance: &facts,
            what: None,
        })
        .allowed
    }))
}

/// The conversation scope a task record ran under.
pub fn task_origin(user_id: Option<&str>, chat_id: &str) -> String {
    match user_id.map(sb_js::trim) {
        Some(user) if !user.is_empty() => user.to_owned(),
        _ => chat_id.to_owned(),
    }
}
