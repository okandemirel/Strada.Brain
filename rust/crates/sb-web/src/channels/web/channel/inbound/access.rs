//! The shared-instance model as this channel applies it: who the caller is, what is refused and
//! whose task a task is.

use sb_contracts::channels::channel_interface::InstanceStanding;
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::ClassificationResult;
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_js::json::Value;
use sb_js::{JsString, is_js_space, js_join, len16, trim_units};
use sb_rt::start;
use sb_security::channels::web::instance_access::{
    AccessDecision, AccessRequest, CommandAuthorization, InstanceActor, InstanceResource,
    InstanceSurface, command_privilege, decide_instance_access, instance_role_of,
};

use super::super::delivery::text_frame;
use super::super::{WebChannel, log_warn};

/// What the ownership of a task says.
#[derive(Clone)]
pub(super) struct Ownership {
    pub allowed: bool,
    pub owner: Option<String>,
    pub reason: Option<String>,
}

/// `reason`, which the model built from `what`'s lossy form, quoting it as it was written.
fn as_written(reason: &str, what: Option<&JsString>) -> JsString {
    let lone = what.filter(|what| what.to_utf8().is_none());
    let Some((what, (before, after))) = lone.and_then(|what| {
        let quoted = format!("\"{}\"", what.to_string_lossy());
        Some((what, reason.split_once(&quoted)?))
    }) else {
        return reason.into();
    };
    js_join(&[before.into(), what.clone(), after.into()], "\"")
}

/// `/${command} ${args.join(" ")}`.trim(). The detector's `args` are lossy, so they are read
/// from the end of the text again, where they stand; an argument that stands before the end is
/// a task id, and plain.
fn command_line(text: &JsString, command: &str, args: &[String]) -> JsString {
    let words: Vec<&[u16]> = trim_units(text.units())
        .split(|&unit| char::from_u32(u32::from(unit)).is_some_and(is_js_space))
        .filter(|word| !word.is_empty())
        .collect();
    let last = words.get(words.len().saturating_sub(args.len())..);
    let written: Option<Vec<JsString>> = last
        .unwrap_or_default()
        .iter()
        .zip(args)
        .map(|(word, arg)| {
            // A phrase may end inside the first argument's word.
            let start = word.len().checked_sub(len16(arg))?;
            let word = JsString::from_units(word.get(start..)?.to_vec());
            (word.to_string_lossy() == *arg).then_some(word)
        })
        .collect();
    let args = written.unwrap_or_else(|| args.iter().map(|arg| arg.as_str().into()).collect());
    let mut line = JsString::from(format!("/{command} ").as_str());
    line.push(&js_join(&args, " "));
    JsString::from_units(trim_units(line.units()).to_vec())
}

impl WebChannel {
    fn send_refusal(&self, chat_id: &str, text: JsString) {
        self.send_to_client(chat_id, text_frame("text", text));
    }

    /// What this instance is: its owner, and whether more than one identity lives here.
    pub(in super::super) fn instance_facts(&self) -> InstanceFacts {
        let read = self.0.identity_store.owner_profile_id().and_then(|owner| {
            Ok(InstanceFacts {
                shared: self.0.identity_store.count()? > 1.0,
                owner_profile_id: owner.filter(|id| !id.is_empty()),
            })
        });
        read.unwrap_or_else(|error| {
            // An unreadable owner is treated as a shared instance with an unknown one.
            log_warn(
                "[WebChannel] identity store unreadable — treating instance as shared",
                &[("error", error.message().to_owned().into())],
            );
            InstanceFacts {
                shared: true,
                owner_profile_id: None,
            }
        })
    }

    /// The actor a live socket represents.
    pub(in super::super) fn actor_for(
        &self,
        profile_id: Option<&str>,
        chat_id: Option<&str>,
        facts: &InstanceFacts,
    ) -> InstanceActor {
        let role = instance_role_of(profile_id, facts, |candidate| {
            self.is_issued_profile_id(candidate)
        });
        InstanceActor {
            profile_id: profile_id
                .filter(|_| role != InstanceRole::Unidentified)
                .map(str::to_owned),
            chat_id: chat_id.filter(|id| !id.is_empty()).map(str::to_owned),
            role,
        }
    }

    /// How a web caller stands, for the command handler.
    pub(in super::super) fn standing_of(&self, caller: &ChatCaller) -> Option<InstanceStanding> {
        if caller.channel_type.as_deref() != Some("web") {
            return None;
        }
        let facts = self.instance_facts();
        let role = self
            .actor_for(caller.user_id.as_deref(), Some(&caller.chat_id), &facts)
            .role;
        Some(InstanceStanding { facts, role })
    }

    /// The actor behind a chat, whether or not its socket is live.
    fn actor_for_chat(&self, chat_id: &str, facts: &InstanceFacts) -> InstanceActor {
        let live = self
            .0
            .clients
            .borrow()
            .get(chat_id)
            .map(|client| client.profile_id.borrow().clone());
        let profile_id = live.or_else(|| {
            let key = chat_id.to_owned();
            self.0.profile_by_chat.borrow_mut().get(&key).cloned()
        });
        self.actor_for(profile_id.as_deref(), Some(chat_id), facts)
    }

    /// Asks the model and logs every refusal.
    pub(in super::super) fn decide(
        &self,
        surface: InstanceSurface,
        actor: &InstanceActor,
        resource: Option<&InstanceResource>,
        what: Option<&JsString>,
        facts: &InstanceFacts,
    ) -> AccessDecision {
        let lossy = what.map(JsString::to_string_lossy);
        let decision = decide_instance_access(&AccessRequest {
            surface,
            actor,
            resource,
            instance: facts,
            what: lossy.as_deref().filter(|what| !what.is_empty()),
        });
        if !decision.allowed {
            let text = |value: &Option<String>| value.as_deref().map_or(Value::Null, Value::from);
            log_warn(
                "[WebChannel] instance access refused",
                &[
                    ("surface", surface.as_str().into()),
                    ("code", decision.code.as_str().into()),
                    ("profileId", text(&actor.profile_id).into()),
                    ("chatId", text(&actor.chat_id).into()),
                    ("reason", as_written(&decision.reason, what).into()),
                ],
            );
        }
        decision
    }

    /// Whether a frame stamped with another identity's `origin` may reach `profile_id`.
    pub(in super::super) fn origin_visible_to(
        &self,
        origin: &str,
        profile_id: &str,
        facts: Option<&InstanceFacts>,
    ) -> bool {
        let instance = facts.cloned().unwrap_or_else(|| self.instance_facts());
        // Only an origin this channel issued names an identity to be separated from.
        let resource = InstanceResource {
            profile_id: self.is_issued_profile_id(origin).then(|| origin.to_owned()),
            chat_id: None,
        };
        let actor = InstanceActor {
            role: instance_role_of(Some(profile_id), &instance, |candidate| {
                self.is_issued_profile_id(candidate)
            }),
            profile_id: Some(profile_id.to_owned()),
            chat_id: None,
        };
        decide_instance_access(&AccessRequest {
            surface: InstanceSurface::MonitorFrames,
            actor: &actor,
            resource: Some(&resource),
            instance: &instance,
            what: None,
        })
        .allowed
    }

    /// Whether a frame that acts may be acted on: the socket has completed `session_init` or
    /// `reconnect`. The caller is told when not.
    pub(super) fn has_initialized_session(
        &self,
        chat_id: &str,
        frame_type: impl Into<JsString>,
    ) -> bool {
        let initialized = self
            .0
            .clients
            .borrow()
            .get(chat_id)
            .is_some_and(|client| client.session_initialized.get());
        if initialized {
            return true;
        }
        let frame_type = frame_type.into();
        let reason = js_join(
            &[
                format!("unidentified caller (chat {chat_id}) may not \"").into(),
                frame_type.clone(),
                "\": this socket has not completed session_init, so it presents no identity \
                 this instance issued"
                    .into(),
            ],
            "",
        );
        log_warn(
            "[WebChannel] instance access refused",
            &[
                ("surface", InstanceSurface::InstanceControl.as_str().into()),
                ("code", "deny:unidentified".into()),
                ("chatId", chat_id.into()),
                ("frameType", frame_type.into()),
                ("reason", reason.clone().into()),
            ],
        );
        self.send_refusal(chat_id, js_join(&["Refused: ".into(), reason], ""));
        false
    }

    /// The owner-only powers typed as chat commands.
    pub(super) async fn allow_chat_command(self, chat_id: String, text: JsString) -> bool {
        // A `constructor` or `__proto__` command has no rule: open.
        let Detection::Classified(ClassificationResult::Command(parsed)) = detect_command(&text)
        else {
            return true;
        };
        let privilege = command_privilege(parsed.command, &parsed.args);
        if matches!(privilege, CommandAuthorization::Open) {
            return true;
        }
        let what = command_line(&text, parsed.command.as_str(), &parsed.args);
        // The same requirement the control frames have.
        if !self.has_initialized_session(&chat_id, &what) {
            return false;
        }
        match privilege {
            CommandAuthorization::Open => true,
            CommandAuthorization::Task { task_id } => {
                let safe = !task_id.is_empty()
                    && task_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
                // Not a task id at all: the handler says so.
                if !safe {
                    return true;
                }
                let context = js_join(&["command".into(), what], " ");
                start(self.check_monitor_task_ownership(task_id, chat_id, context)).await
            }
            CommandAuthorization::OwnerOnly { surface } => {
                self.allow_ws_action(surface, &chat_id, None, Some(&what))
            }
        }
    }

    /// Gates a control frame on `surface`; the client is told when refused.
    pub(super) fn allow_ws_action(
        &self,
        surface: InstanceSurface,
        chat_id: &str,
        resource: Option<&InstanceResource>,
        what: Option<&JsString>,
    ) -> bool {
        let facts = self.instance_facts();
        let actor = self.actor_for_chat(chat_id, &facts);
        let decision = self.decide(surface, &actor, resource, what, &facts);
        if decision.allowed {
            return true;
        }
        let reason = as_written(&decision.reason, what);
        self.send_refusal(chat_id, js_join(&["Refused: ".into(), reason], ""));
        false
    }

    /// Whose task `task_id` is, asked for `chat_id`.
    pub(super) async fn check_task_ownership(
        self,
        task_id: String,
        chat_id: String,
        context: JsString,
    ) -> Ownership {
        let resolver = self.0.task_owner_resolver.borrow().clone();
        let Some(resolver) = resolver else {
            return Ownership {
                allowed: true,
                owner: None,
                reason: None,
            };
        };
        let owner = match start(resolver(task_id.clone())).await {
            Ok(owner) => owner,
            Err(error) => {
                log_warn(
                    "task ownership resolver threw — asking the model instead",
                    &[
                        ("context", context.clone().into()),
                        ("taskId", task_id.as_str().into()),
                        ("error", error.message.into()),
                    ],
                );
                return self.decide_unowned_task(&task_id, &chat_id, &context);
            }
        };
        let Some(owner) = owner else {
            return self.decide_unowned_task(&task_id, &chat_id, &context);
        };
        let allowed = owner == chat_id;
        if !allowed {
            log_warn(
                "task ownership mismatch — cross-chat action rejected",
                &[
                    ("context", context.into()),
                    ("taskId", task_id.into()),
                    ("chatId", chat_id.into()),
                    ("owner", owner.as_str().into()),
                ],
            );
        }
        Ownership {
            allowed,
            owner: Some(owner),
            reason: None,
        }
    }

    /// A task nobody can be shown to own is instance traffic.
    fn decide_unowned_task(&self, task_id: &str, chat_id: &str, context: &JsString) -> Ownership {
        let facts = self.instance_facts();
        let actor = self.actor_for_chat(chat_id, &facts);
        let resource = InstanceResource {
            profile_id: None,
            chat_id: None,
        };
        let decision = self.decide(
            InstanceSurface::TaskControl,
            &actor,
            Some(&resource),
            Some(&task_id.into()),
            &facts,
        );
        if decision.allowed {
            return Ownership {
                allowed: true,
                owner: None,
                reason: None,
            };
        }
        log_warn(
            "task ownership unknown — refused by the shared-instance model",
            &[
                ("context", context.clone().into()),
                ("taskId", task_id.into()),
                ("chatId", chat_id.into()),
                ("code", decision.code.as_str().into()),
            ],
        );
        Ownership {
            allowed: false,
            owner: None,
            reason: Some(decision.reason),
        }
    }

    pub(super) async fn check_monitor_task_ownership(
        self,
        task_id: String,
        chat_id: String,
        context: JsString,
    ) -> bool {
        let ownership = start(self.clone().check_task_ownership(
            task_id.clone(),
            chat_id.clone(),
            context.clone(),
        ))
        .await;
        if ownership.allowed {
            return true;
        }
        let reason = ownership.reason.unwrap_or_else(|| {
            self.task_refusal_reason(&task_id, &chat_id, ownership.owner.as_deref(), &context)
        });
        self.send_refusal(&chat_id, format!("Refused: {reason}.").into());
        false
    }

    /// Names the identity that was refused and what it tried.
    pub(super) fn task_refusal_reason(
        &self,
        task_id: &str,
        chat_id: &str,
        owner: Option<&str>,
        context: &JsString,
    ) -> String {
        let facts = self.instance_facts();
        let actor = self.actor_for_chat(chat_id, &facts);
        let owner_profile_id = owner.filter(|owner| !owner.is_empty()).and_then(|owner| {
            let key = owner.to_owned();
            self.0.profile_by_chat.borrow_mut().get(&key).cloned()
        });
        let refused_who = match actor.profile_id.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => format!("{} identity {id}", actor.role.as_str()),
            None => format!("unidentified caller (chat {chat_id})"),
        };
        let belongs_to = match owner_profile_id.filter(|id| !id.is_empty()) {
            Some(id) => format!("identity {id}"),
            None => format!("chat {}", owner.unwrap_or("null")),
        };
        let reason = format!(
            "{refused_who} may not control this task \"{task_id}\": it belongs to {belongs_to}"
        );
        log_warn(
            "[WebChannel] instance access refused",
            &[
                ("surface", InstanceSurface::TaskControl.as_str().into()),
                ("code", "deny:other-identity".into()),
                ("context", context.clone().into()),
                (
                    "profileId",
                    actor
                        .profile_id
                        .as_deref()
                        .map_or(Value::Null, Value::from)
                        .into(),
                ),
                ("chatId", chat_id.into()),
                ("reason", reason.clone().into()),
            ],
        );
        reason
    }
}
