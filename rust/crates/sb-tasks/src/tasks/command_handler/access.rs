//! Who may act on what, from chat (TSK-6): the shared-instance model applied to typed commands
//! on the channels that have no gate of their own.

use std::collections::BTreeMap;
use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::{Task, TaskCommand};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_log::logger::MetaValue;
use sb_security::channels::web::instance_access::{
    AccessRequest, CommandAuthorization, InstanceActor, InstanceResource, InstanceSurface,
    command_privilege, decide_instance_access,
};

use super::commands::{CommandHandler, joined, lossy};
use super::format::{cat, units};
use crate::js::{Level, log};

/// How one chat channel's callers stand in the shared-instance model.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatChannelAccess {
    /// The channel applies the model before dispatch (web), or only the operator can type into
    /// it (cli).
    Gated,
    /// The channel admits callers by id.
    Roster {
        user_ids: Vec<String>,
        open_membership: Option<bool>,
        /// The operator's ids on this channel; they win over the single-id inference.
        owner_ids: Option<Vec<String>>,
    },
}

/// The model's facts about this instance as one caller's channel sees it, and the caller's role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatInstanceStanding {
    pub facts: InstanceFacts,
    pub role: InstanceRole,
}

pub trait ChatInstanceAuthority {
    fn standing_of(&self, caller: &ChatCaller) -> Result<ChatInstanceStanding, AppError>;
}

/// A channel that issues its own identities (the web portal) and can say how a caller stands;
/// `None` for a caller it does not know.
pub trait ChatStandingSource {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<ChatInstanceStanding>;
}

/// With nothing wired the caller is the owner of an unshared instance.
fn sole_owner() -> ChatInstanceStanding {
    ChatInstanceStanding {
        facts: InstanceFacts {
            shared: false,
            owner_profile_id: None,
        },
        role: InstanceRole::Owner,
    }
}

/// The names a plain object answers for without holding them: `channels["constructor"]` finds
/// one, and it has no `userIds` to read.
const OBJECT_MEMBERS: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

pub(super) fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message.into())
    }
}

/// `[...new Set(list.map((id) => id.trim()).filter(Boolean))]`.
fn distinct(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in list {
        let id = sb_js::trim(id);
        if !id.is_empty() && !out.iter().any(|seen| seen == id) {
            out.push(id.to_owned());
        }
    }
    out
}

struct ConfiguredAuthority {
    channels: BTreeMap<String, ChatChannelAccess>,
    source: Option<Rc<dyn ChatStandingSource>>,
}

impl ChatInstanceAuthority for ConfiguredAuthority {
    fn standing_of(&self, caller: &ChatCaller) -> Result<ChatInstanceStanding, AppError> {
        if let Some(answered) = self
            .source
            .as_ref()
            .and_then(|source| source.instance_standing_of(caller))
        {
            return Ok(answered);
        }
        let channel = caller.channel_type.as_deref().filter(|c| !c.is_empty());
        let access = match channel {
            Some(name) => match self.channels.get(name) {
                Some(access) => Some(access),
                None if OBJECT_MEMBERS.contains(&name) => {
                    return Err(type_error(
                        "Cannot read properties of undefined (reading 'map')",
                    ));
                }
                None => None,
            },
            None => None,
        };
        // A route nobody described vouches for nobody.
        let Some(access) = access else {
            return Ok(ChatInstanceStanding {
                facts: InstanceFacts {
                    shared: true,
                    owner_profile_id: None,
                },
                role: InstanceRole::Unidentified,
            });
        };
        let ChatChannelAccess::Roster {
            user_ids,
            open_membership,
            owner_ids,
        } = access
        else {
            return Ok(sole_owner());
        };
        let ids = distinct(user_ids);
        let sole = ids.len() == 1 && *open_membership != Some(true);
        // A shared roster has an owner only when one is named.
        let named = distinct(owner_ids.as_deref().unwrap_or_default());
        let owners = if !named.is_empty() {
            named
        } else if sole {
            ids
        } else {
            Vec::new()
        };
        let user_id = caller.user_id.as_deref().map(sb_js::trim);
        let owner = user_id.is_some_and(|id| !id.is_empty() && owners.iter().any(|o| o == id));
        Ok(ChatInstanceStanding {
            facts: InstanceFacts {
                shared: !sole,
                owner_profile_id: match owners.as_slice() {
                    [only] => Some(only.clone()),
                    _ => None,
                },
            },
            role: if owner {
                InstanceRole::Owner
            } else {
                InstanceRole::Guest
            },
        })
    }
}

pub fn chat_instance_authority(
    channels: BTreeMap<String, ChatChannelAccess>,
    source: Option<Rc<dyn ChatStandingSource>>,
) -> Rc<dyn ChatInstanceAuthority> {
    Rc::new(ConfiguredAuthority { channels, source })
}

fn numbers(list: &[f64]) -> Vec<String> {
    list.iter().map(|n| number_to_string(*n)).collect()
}

fn roster(
    user_ids: Vec<String>,
    open_membership: Option<bool>,
    owner_ids: Vec<String>,
) -> ChatChannelAccess {
    ChatChannelAccess::Roster {
        user_ids,
        open_membership,
        owner_ids: Some(owner_ids),
    }
}

/// Each chat channel's standing, from the allowlists the channels themselves enforce.
pub fn chat_channel_access_from_config(config: &Config) -> BTreeMap<String, ChatChannelAccess> {
    let telegram = &config.telegram;
    let discord = &config.discord;
    let slack = &config.slack;
    BTreeMap::from(
        [
            ("web", ChatChannelAccess::Gated),
            ("cli", ChatChannelAccess::Gated),
            (
                "telegram",
                roster(
                    numbers(&telegram.allowed_user_ids),
                    None,
                    numbers(telegram.owner_user_ids.as_deref().unwrap_or_default()),
                ),
            ),
            (
                "discord",
                roster(
                    discord.allowed_user_ids.clone(),
                    Some(!discord.allowed_role_ids.is_empty()),
                    discord.owner_user_ids.clone().unwrap_or_default(),
                ),
            ),
            (
                "slack",
                roster(
                    slack.allowed_user_ids.clone().unwrap_or_default(),
                    None,
                    slack.owner_user_ids.clone().unwrap_or_default(),
                ),
            ),
        ]
        .map(|(name, access)| (name.to_owned(), access)),
    )
}

pub(super) fn identity_key(chat_id: &str, user_id: Option<&str>) -> String {
    match user_id.map(sb_js::trim) {
        Some(id) if !id.is_empty() => id.to_owned(),
        _ => chat_id.to_owned(),
    }
}

/// Whom a task belongs to, as the model sees it.
fn task_resource(task: &Task) -> InstanceResource {
    let none = InstanceResource::default();
    let requester = task.user_id.as_deref().map(sb_js::trim);
    if let Some(requester) = requester.filter(|r| !r.is_empty()) {
        return InstanceResource {
            profile_id: Some(requester.to_owned()),
            ..none
        };
    }
    if task.origin == Some(TaskOrigin::Daemon) || task.chat_id.is_empty() {
        return none;
    }
    InstanceResource {
        chat_id: Some(task.chat_id.clone()),
        ..none
    }
}

/// What was decided for a caller, and why.
pub(super) struct Decided {
    pub allowed: bool,
    pub reason: JsString,
}

/// `reason` with the thing it quotes as it was typed.
fn reason_about(reason: &str, what: &JsString) -> JsString {
    match reason.split_once(&format!("\"{}\"", what.to_string_lossy())) {
        Some((before, after)) => cat(&[
            &units(before),
            &units("\""),
            what.units(),
            &units("\""),
            &units(after),
        ]),
        None => reason.into(),
    }
}

impl CommandHandler {
    fn standing_of(&self, caller: &ChatCaller) -> Result<ChatInstanceStanding, AppError> {
        match &self.instance_authority {
            Some(authority) => authority.standing_of(caller),
            None => Ok(sole_owner()),
        }
    }

    /// Asks the shared-instance model on behalf of a chat caller, who is always identified:
    /// without a user id the chat is the identity.
    pub(super) fn decide_for_caller(
        &self,
        caller: &ChatCaller,
        surface: InstanceSurface,
        what: &JsString,
        resource: Option<&InstanceResource>,
        quiet: bool,
    ) -> Result<Decided, AppError> {
        let ChatInstanceStanding { facts, role } = self.standing_of(caller)?;
        let actor = InstanceActor {
            role,
            profile_id: Some(identity_key(&caller.chat_id, caller.user_id.as_deref())),
            chat_id: Some(caller.chat_id.clone()),
        };
        let decision = decide_instance_access(&AccessRequest {
            surface,
            actor: &actor,
            instance: &facts,
            what: Some(&what.to_string_lossy()),
            resource,
        });
        let reason = reason_about(&decision.reason, what);
        if !decision.allowed && !quiet {
            log(
                Level::Warn,
                "[CommandHandler] instance access refused",
                [
                    ("surface", surface.as_str().into()),
                    ("code", decision.code.as_str().into()),
                    ("chatId", caller.chat_id.as_str().into()),
                    ("channelType", channel_value(caller)),
                    ("reason", reason.clone().into()),
                ],
            );
        }
        Ok(Decided {
            allowed: decision.allowed,
            reason,
        })
    }

    /// `quiet` when filtering a chat's list: skipping a neighbour's task is not a refusal worth
    /// logging.
    pub(super) fn may_act_on_task(
        &self,
        task: &Task,
        caller: &ChatCaller,
        quiet: bool,
    ) -> Result<bool, AppError> {
        let resource = task_resource(task);
        Ok(self
            .decide_for_caller(
                caller,
                InstanceSurface::TaskControl,
                &task.id.as_str().into(),
                Some(&resource),
                quiet,
            )?
            .allowed)
    }

    /// The task a command names, or `None` when there is none the caller may act on.
    pub(super) fn caller_task(
        &self,
        task_id: &str,
        caller: &ChatCaller,
    ) -> Result<Option<Task>, AppError> {
        let Some(task) = self.task_manager.task_status(task_id)? else {
            return Ok(None);
        };
        Ok(self.may_act_on_task(&task, caller, false)?.then_some(task))
    }

    /// Refuses, and says why, any form the model calls owner-only that this caller may not use.
    pub(super) async fn refused_for_caller(
        &self,
        caller: &ChatCaller,
        command: TaskCommand,
        args: &[JsString],
    ) -> Result<bool, AppError> {
        let privilege = command_privilege(command, &lossy(args));
        let CommandAuthorization::OwnerOnly { surface } = privilege else {
            return Ok(false);
        };
        let typed = cat(&[
            &units(&format!("/{} ", command.as_str())),
            joined(args, 0).units(),
        ]);
        let what = JsString::from_units(sb_js::trim_units(typed.units()).to_vec());
        let decision = self.decide_for_caller(caller, surface, &what, None, false)?;
        if decision.allowed {
            return Ok(false);
        }
        // The refusal stands whether or not the notice arrives.
        let said = self.say_about(&caller.chat_id, "Refused: ", &decision.reason, ".");
        if let Err(error) = said.await {
            log(
                Level::Warn,
                "[CommandHandler] refusal notice not delivered",
                [
                    ("chatId", caller.chat_id.as_str().into()),
                    ("channelType", channel_value(caller)),
                    ("error", error.message.as_str().into()),
                ],
            );
        }
        Ok(true)
    }

    /// True, with the chat told why, when replaying this run would start a second copy of it.
    pub(super) async fn refuse_while_running(
        &self,
        chat_id: &str,
        run_id: &str,
    ) -> Result<bool, AppError> {
        let running =
            sb_goals::tasks::checkpoint_replay::try_running_attempt(&*self.task_manager, run_id)?;
        let Some(running) = running else {
            return Ok(false);
        };
        let notice =
            sb_goals::tasks::checkpoint_replay::still_running_notice(&running.id, running.status);
        self.say(chat_id, &notice).await?;
        Ok(true)
    }
}

fn channel_value(caller: &ChatCaller) -> MetaValue {
    match &caller.channel_type {
        Some(channel) => channel.as_str().into(),
        None => MetaValue::Data(Value::Null),
    }
}
