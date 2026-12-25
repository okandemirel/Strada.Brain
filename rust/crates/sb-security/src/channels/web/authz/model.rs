//! The surfaces, their policies and the one decision (`instance-access.ts`).

use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};

macro_rules! named {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &[$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }
        }
    };
}

named!(
    /// The surfaces the portal exposes, in the order of the policy table.
    InstanceSurface {
        MonitorFrames = "monitor:frames",
        ChatFrames = "chat:frames",
        ConfirmationAnswer = "confirmation:answer",
        AttachmentRead = "attachment:read",
        CanvasState = "canvas:state",
        TaskControl = "task:control",
        InstanceControl = "instance:control",
        SetupWrite = "setup:write",
    }
);

named!(
    /// `own-identity`: every identity may act on its own traffic and nothing else.
    /// `owner-only`: only the instance owner may act at all.
    SurfaceScope {
        OwnIdentity = "own-identity",
        OwnerOnly = "owner-only",
    }
);

named!(AccessCode {
    AllowOwner = "allow:owner",
    AllowSelf = "allow:self",
    AllowUnattributed = "allow:unattributed",
    AllowSoleIdentity = "allow:sole-identity",
    DenyGuestOwnerOnly = "deny:guest-owner-only",
    DenyOtherIdentity = "deny:other-identity",
    DenyUnidentified = "deny:unidentified",
    DenyUnattributable = "deny:unattributable",
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfacePolicy {
    pub scope: SurfaceScope,
    /// What belongs to no identity here is everyone's (true) or nobody's (false).
    pub unattributed_is_public: bool,
    /// What belongs to no identity is the instance's own work, and so the owner's.
    pub unattributed_is_instance_traffic: bool,
    /// Reads into a refusal: "<who> may not <verb>".
    pub verb: &'static str,
    pub owner: &'static str,
    pub guest: &'static str,
}

const fn own(verb: &'static str, owner: &'static str) -> SurfacePolicy {
    SurfacePolicy {
        scope: SurfaceScope::OwnIdentity,
        unattributed_is_public: false,
        unattributed_is_instance_traffic: false,
        verb,
        owner,
        guest: owner,
    }
}

const fn owner_only(verb: &'static str, owner: &'static str) -> SurfacePolicy {
    SurfacePolicy {
        scope: SurfaceScope::OwnerOnly,
        unattributed_is_public: false,
        unattributed_is_instance_traffic: false,
        verb,
        owner,
        guest: "nothing",
    }
}

const MONITOR_FRAMES: SurfacePolicy = SurfacePolicy {
    unattributed_is_public: true,
    ..own(
        "see these monitor frames",
        "own boards + unattributed/other-channel frames",
    )
};
const CHAT_FRAMES: SurfacePolicy = own("read this chat", "own chat only");
const CONFIRMATION_ANSWER: SurfacePolicy =
    own("answer this confirmation", "own prompts/gates only");
const ATTACHMENT_READ: SurfacePolicy = own("download this attachment", "own attachments only");
const CANVAS_STATE: SurfacePolicy = own("read or change this canvas", "own canvas only");
const TASK_CONTROL: SurfacePolicy = SurfacePolicy {
    unattributed_is_instance_traffic: true,
    ..own(
        "control this task",
        "own tasks only (cancel/retry/resume/move/gate)",
    )
};
const INSTANCE_CONTROL: SurfacePolicy = owner_only(
    "control this instance",
    "daemon start/stop, autonomous mode, provider switch, pause/resume the run",
);
const SETUP_WRITE: SurfacePolicy = owner_only(
    "change this instance's setup",
    "setup, settings, .env, provider/budget/routing config, vault registration",
);

/// `SURFACE_POLICY[surface]`.
pub fn surface_policy(surface: InstanceSurface) -> &'static SurfacePolicy {
    match surface {
        InstanceSurface::MonitorFrames => &MONITOR_FRAMES,
        InstanceSurface::ChatFrames => &CHAT_FRAMES,
        InstanceSurface::ConfirmationAnswer => &CONFIRMATION_ANSWER,
        InstanceSurface::AttachmentRead => &ATTACHMENT_READ,
        InstanceSurface::CanvasState => &CANVAS_STATE,
        InstanceSurface::TaskControl => &TASK_CONTROL,
        InstanceSurface::InstanceControl => &INSTANCE_CONTROL,
        InstanceSurface::SetupWrite => &SETUP_WRITE,
    }
}

/// Who is asking. No `profile_id`: no identity this channel issued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceActor {
    pub profile_id: Option<String>,
    pub chat_id: Option<String>,
    pub role: InstanceRole,
}

/// Who the thing being touched belongs to. Both absent: nobody's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstanceResource {
    pub profile_id: Option<String>,
    pub chat_id: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct AccessRequest<'a> {
    pub surface: InstanceSurface,
    pub actor: &'a InstanceActor,
    pub resource: Option<&'a InstanceResource>,
    pub instance: &'a InstanceFacts,
    /// The concrete thing being touched, for the reason.
    pub what: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessDecision {
    pub allowed: bool,
    pub code: AccessCode,
    pub surface: InstanceSurface,
    pub reason: String,
}

/// The role of `profile_id` on an instance.
pub fn instance_role_of(
    profile_id: Option<&str>,
    facts: &InstanceFacts,
    is_issued_identity: impl FnOnce(&str) -> bool,
) -> InstanceRole {
    let Some(profile_id) = profile_id.filter(|id| !id.is_empty()) else {
        return InstanceRole::Unidentified;
    };
    if facts.owner_profile_id.as_deref() == Some(profile_id) {
        return InstanceRole::Owner;
    }
    if is_issued_identity(profile_id) {
        InstanceRole::Guest
    } else {
        InstanceRole::Unidentified
    }
}

/// An unattributed caller is served only where no second identity and no owner exist.
fn anonymous_fallback_available(instance: &InstanceFacts) -> bool {
    !instance.shared && instance.owner_profile_id.is_none()
}

/// A string JavaScript takes for true.
fn truthy(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

fn name_actor(actor: &InstanceActor) -> String {
    if let Some(id) = truthy(actor.profile_id.as_deref()) {
        return format!("{} identity {id}", actor.role.as_str());
    }
    if let Some(chat) = truthy(actor.chat_id.as_deref()) {
        return format!("unidentified caller (chat {chat})");
    }
    "unidentified caller".to_owned()
}

fn name_resource(resource: Option<&InstanceResource>) -> String {
    if let Some(id) = resource.and_then(|r| truthy(r.profile_id.as_deref())) {
        return format!("identity {id}");
    }
    if let Some(chat) = resource.and_then(|r| truthy(r.chat_id.as_deref())) {
        return format!("chat {chat}");
    }
    "another identity".to_owned()
}

/// May this actor touch this surface? The single decision point of the model.
pub fn decide_instance_access(req: &AccessRequest<'_>) -> AccessDecision {
    let surface = req.surface;
    let policy = surface_policy(surface);
    let who = name_actor(req.actor);
    let what = truthy(req.what).map_or_else(String::new, |w| format!(" \"{w}\""));
    let owner_name = truthy(req.instance.owner_profile_id.as_deref()).map_or_else(
        || "the instance owner".to_owned(),
        |id| format!("the instance owner {id}"),
    );
    let verb = policy.verb;
    let decide = |code: AccessCode, reason: String| AccessDecision {
        allowed: code.as_str().starts_with("allow:"),
        code,
        surface,
        reason,
    };
    let no_identity_to_separate = || {
        decide(
            AccessCode::AllowSoleIdentity,
            format!(
                "{who} may {verb}{what}: this instance has recorded no owner and no other identity, so there is no identity to separate it from"
            ),
        )
    };

    if policy.scope == SurfaceScope::OwnerOnly {
        if req.actor.role == InstanceRole::Owner {
            return decide(
                AccessCode::AllowOwner,
                format!("{who} owns this instance and may {verb}{what}"),
            );
        }
        if req.actor.role == InstanceRole::Guest {
            return decide(
                AccessCode::DenyGuestOwnerOnly,
                format!("{who} may not {verb}{what} on a shared instance — only {owner_name} may"),
            );
        }
        // An owner-only power needs verified ownership once an owner exists.
        if anonymous_fallback_available(req.instance) {
            return no_identity_to_separate();
        }
        let why = if req.instance.shared {
            "this instance is shared by more than one identity and the request named none"
        } else {
            "this instance has an owner and the request named no identity"
        };
        return decide(
            AccessCode::DenyUnidentified,
            format!(
                "{who} may not {verb}{what}: {why}, so it cannot be attributed to {owner_name}"
            ),
        );
    }

    // own-identity: act on your own traffic, and nothing else.
    let resource_profile = req.resource.and_then(|r| r.profile_id.as_deref());
    let resource_chat = req.resource.and_then(|r| r.chat_id.as_deref());
    if resource_profile.is_none() && resource_chat.is_none() {
        if policy.unattributed_is_public {
            return decide(
                AccessCode::AllowUnattributed,
                format!(
                    "{who} may {verb}{what}: it belongs to no identity on this instance and this surface is shared by all of them"
                ),
            );
        }
        // Instance traffic first: the instance's work is the owner's.
        if policy.unattributed_is_instance_traffic && req.actor.role == InstanceRole::Owner {
            return decide(
                AccessCode::AllowOwner,
                format!(
                    "{who} may {verb}{what}: no identity is recorded for it, so it is this instance's own work and the owner controls it"
                ),
            );
        }
        if !req.instance.shared {
            return decide(
                AccessCode::AllowSoleIdentity,
                format!(
                    "{who} may {verb}{what}: no identity is recorded for it and this instance has a single identity"
                ),
            );
        }
        return decide(
            AccessCode::DenyUnattributable,
            format!(
                "{who} may not {verb}{what}: no identity is recorded for it on a shared instance, so no caller can be shown to own it"
            ),
        );
    }
    let own = |actor: &Option<String>, resource: Option<&str>| {
        actor.is_some() && actor.as_deref() == resource
    };
    if own(&req.actor.profile_id, resource_profile) || own(&req.actor.chat_id, resource_chat) {
        return decide(
            AccessCode::AllowSelf,
            format!("{who} may {verb}{what}: its own"),
        );
    }
    if req.actor.profile_id.is_none() && anonymous_fallback_available(req.instance) {
        return no_identity_to_separate();
    }
    decide(
        AccessCode::DenyOtherIdentity,
        format!(
            "{who} may not {verb}{what}: it belongs to {}",
            name_resource(req.resource)
        ),
    )
}

/// A row of [`describe_access_model`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessModelRow {
    pub surface: InstanceSurface,
    pub scope: SurfaceScope,
    pub owner: &'static str,
    pub guest: &'static str,
}

/// The model as a table.
pub fn describe_access_model() -> Vec<AccessModelRow> {
    InstanceSurface::ALL
        .iter()
        .map(|&surface| {
            let policy = surface_policy(surface);
            AccessModelRow {
                surface,
                scope: policy.scope,
                owner: policy.owner,
                guest: policy.guest,
            }
        })
        .collect()
}
