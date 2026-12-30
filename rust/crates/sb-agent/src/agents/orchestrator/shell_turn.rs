//! What the shell does around a turn: the hosts it lends, disposal and cleanup, the profile
//! sentences of a prompt, goal decomposition, the vault write hook and the runner wiring.

use std::cell::OnceCell;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    MessageContent, TokenUsage, UserContent,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::{SYSTEM_RUN_CHANNELS, TaskCommand};
use sb_contracts::traits::VaultDirectory;
use sb_contracts::types::index::ImageSource;
use sb_contracts::vault::vault_interface::{IVault, VaultKind};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::port::create_agent_core_port;
use sb_engine::agent_core::engine::reflection::{ProactiveDecomposition, ReactiveDecomposition};
use sb_engine::agent_core::runner::orchestrator_port::AgentRunSetupInput;
use sb_engine::agent_core::runner::runner_factory::{
    AgentCoreHooks, AgentCorePort, RunnerHostOrchestrator,
};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString, trim_units};
use sb_prompt::agents::orchestrator_text_utils::directives::{
    DirectiveProfile, extract_natural_language_directive_updates,
};
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_identity_key;
use sb_retrieval::vault::write_hook::{ReindexingVault, WriteHook};
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::{Task, date_now, start, yield_now};
use sb_security::security::dm_policy::AutonomousPreferences;
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_session::agents::orchestrator_session_manager_task_turn::fresh_run_session;
use sb_turn::agents::orchestrator_write_gate::{ChatWork, ChatWriteHost};

use super::dependency_setup::setup_prompt_key;
use super::run_scope::TaskExecutionContext;
use super::tool_execution::log;
use super::{
    DEFAULT_IMAGE_PROMPT, EngineShell, NATURAL_LANGUAGE_BUILTIN_PERSONAS, Orchestrator,
    build_user_content,
};
use crate::agents::orchestrator_goal_decomposition::{
    GoalDecompositionDeps, GoalTreeSink, ProactiveOptions, ReactiveOptions,
    run_proactive_goal_decomposition, run_reactive_goal_decomposition,
};
use crate::error::AgentError;

fn js<T>(result: Result<T, JsError>) -> Result<T, AppError> {
    result.map_err(|e| AppError::new(e.to_string()))
}

fn store<T, E: std::fmt::Display>(result: Result<T, E>) -> Result<T, AppError> {
    result.map_err(|e| AppError::new(e.to_string()))
}

thread_local! {
    /// The chat work records of a run that was given none.
    static CHAT_WORK: OnceCell<ChatWork> = const { OnceCell::new() };
}

/// The turn, the lock it is tracked under, and its chat.
type Queued = (Task<Result<(), AppError>>, Task<()>, String);

/// `Promise.resolve()`.
fn settled() -> Task<()> {
    let task = Task::pending();
    task.settle(());
    task
}

fn default_chat_work() -> ChatWork {
    CHAT_WORK.with(|cell| {
        cell.get_or_init(|| {
            let db = sb_sqlite::Db::spawn();
            Rc::new(move || {
                let db = db.as_ref().map_err(|e| AppError::new(e.to_string()))?;
                store(sb_records::tasks::chat_work_store::chat_work_store(db))
            })
        })
        .clone()
    })
}

struct Reindexing(Rc<dyn IVault>);

impl ReindexingVault for Reindexing {
    fn root_path(&self) -> String {
        self.0.root_path()
    }

    fn reindex_file(&self, rel_path: String) -> LocalFuture<'static, Result<bool, AppError>> {
        match self.0.reindex_file(rel_path) {
            Some(reindexed) => reindexed,
            None => Box::pin(std::future::ready(Err(AppError {
                name: "TypeError".to_owned(),
                message: "opts.vault.reindexFile is not a function".to_owned(),
                code: None,
                spend: None,
                class: None,
            }))),
        }
    }
}

/// The path an edit or write tool names.
fn write_tool_path(input: &Value) -> Option<String> {
    let fields = input.as_object()?;
    ["file_path", "path", "filePath", "filename"]
        .into_iter()
        .find_map(|key| {
            fields
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(JsString::to_string_lossy)
        })
}

/// The content of a user message as the session holds it.
pub(super) fn user_content_value(content: &UserContent) -> Value {
    let blocks = match content {
        UserContent::Text(text) => return Value::String(text.clone()),
        UserContent::Blocks(blocks) => blocks,
    };
    let block = |members: Vec<(&str, Value)>| {
        let mut object = Object::new();
        for (key, value) in members {
            object.insert(key, value);
        }
        Value::Object(object)
    };
    Value::Array(
        blocks
            .iter()
            .map(|b| match b {
                MessageContent::Text { text } => block(vec![
                    ("type", Value::from("text")),
                    ("text", Value::String(text.clone())),
                ]),
                MessageContent::Image { source } => {
                    let source = match source {
                        ImageSource::Url { url } => block(vec![
                            ("type", Value::from("url")),
                            ("url", Value::from(url.as_str())),
                        ]),
                        ImageSource::Base64 { media_type, data } => block(vec![
                            ("type", Value::from("base64")),
                            ("media_type", Value::from(media_type.as_str())),
                            ("data", Value::from(data.as_str())),
                        ]),
                    };
                    block(vec![("type", Value::from("image")), ("source", source)])
                }
                MessageContent::ToolUse { id, name, input } => block(vec![
                    ("type", Value::from("tool_use")),
                    ("id", id.clone()),
                    ("name", Value::from(name.as_str())),
                    ("input", input.clone()),
                ]),
                MessageContent::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let mut members = vec![
                        ("type", Value::from("tool_result")),
                        ("tool_use_id", tool_use_id.clone()),
                        ("content", Value::String(content.clone())),
                    ];
                    if let Some(is_error) = is_error {
                        members.push(("is_error", Value::Bool(*is_error)));
                    }
                    block(members)
                }
            })
            .collect(),
    )
}

impl Orchestrator {
    pub(crate) fn chat_write_host(&self) -> Result<ChatWriteHost, AgentError> {
        let channel: Rc<dyn Channel> = self.channel.clone();
        Ok(ChatWriteHost {
            channel,
            // A hub answers per chat; a channel without the method can ask.
            can_request_confirmation: {
                let channel: Rc<dyn Channel> = self.channel.clone();
                Some(Rc::new(move |chat_id: &str| {
                    channel.can_request_confirmation(chat_id).unwrap_or(true)
                }))
            },
            dm_policy: self.dm_policy.clone(),
            profiles: self.user_profile_store.clone().map(|store| store as _),
            autonomous_default:
                sb_memory::memory::unified::user_profile_store::AutonomousDefaultOptions {
                    enabled: self.autonomous_default_enabled,
                    hours: self.autonomous_default_hours,
                    now: None,
                },
            require_confirmation: self.require_confirmation,
            source_project_path: self.source_project_path.clone(),
            chat_work: self.chat_work.clone().unwrap_or_else(default_chat_work),
            random_uuid: Rc::new(super::engine_bridge::random_uuid),
        })
    }

    /// Takes one message from a channel. Messages of a chat run one after the other; the setup
    /// prompts are answered inside the same order.
    pub fn handle_message(
        self: &Rc<Self>,
        msg: IncomingMessage,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.handle_message.clone() {
            return hook(msg);
        }
        match self.queue_message(msg) {
            Ok((current, tracked, chat_id)) => {
                let this = self.clone();
                Box::pin(async move {
                    let result = current.await;
                    let locks = &this.session_manager.session_locks;
                    let ours = locks
                        .borrow()
                        .get(&chat_id)
                        .is_some_and(|held| held.ptr_eq(&tracked));
                    if ours {
                        locks.borrow_mut().remove(&chat_id);
                    }
                    result
                })
            }
            Err(error) => Box::pin(std::future::ready(Err(error))),
        }
    }

    /// The part of `handleMessage` before its first await: the turn chained on the chat's last.
    fn queue_message(self: &Rc<Self>, msg: IncomingMessage) -> Result<Queued, AppError> {
        // No path authorization is recorded here: the channel wiring records it for real
        // messages, and the other callers pass a brief or a replay.
        let chat_id = msg.chat_id.clone();
        self.remember_routing(&chat_id, &msg);
        let identity_key = resolve_identity_key(
            &chat_id,
            Some(&msg.user_id),
            msg.conversation_id.as_deref(),
            self.user_profile_store.as_deref().map(|s| s as _),
            Some(msg.channel_type.as_str()),
        )
        .map_err(|e| AppError::new(e.to_string()))?;
        let existing = self.get_task_execution_context();
        let task_run_id = existing
            .as_ref()
            .and_then(|c| c.task_run_id.clone())
            .unwrap_or_else(|| format!("taskrun_{}", super::engine_bridge::random_uuid()));
        let context = TaskExecutionContext {
            chat_id: chat_id.clone(),
            conversation_id: msg.conversation_id.clone(),
            user_id: Some(msg.user_id.clone()),
            identity_key: Some(identity_key),
            task_run_id: Some(task_run_id),
            answering: Some(existing.is_none()),
            delegated: None,
        };

        let previous = self
            .session_manager
            .session_locks
            .borrow()
            .get(&chat_id)
            .cloned()
            .unwrap_or_else(settled);
        let this = self.clone();
        let current: Task<Result<(), AppError>> = start(async move {
            previous.await;
            let run = this.clone();
            let turn = this
                .with_task_execution_context(context, move || async move {
                    run.route_message(msg).await.map_err(AgentError::from)
                })
                .await;
            // The callback of `then` returns a promise too.
            yield_now().await;
            yield_now().await;
            turn.map_err(AgentError::into_app_error)
        });
        let watched = current.clone();
        let chat = chat_id.clone();
        let tracked: Task<()> = start(async move {
            if let Err(error) = watched.await
                && let Ok(logger) = log()
            {
                let mut meta = sb_log::Meta::new();
                meta.insert("chatId", chat.as_str());
                meta.insert("error", error.message);
                let _ = logger.error("Session lock error", Some(meta));
            }
        });
        self.session_manager
            .session_locks
            .borrow_mut()
            .replace(chat_id.clone(), tracked.clone());
        Ok((current, tracked, chat_id))
    }

    /// `return this.x(msg)` in an async arrow: the promise is adopted two ticks after it
    /// settles.
    async fn route_message(self: Rc<Self>, msg: IncomingMessage) -> Result<(), AppError> {
        let turn = self.dispatch_message(msg).await;
        yield_now().await;
        yield_now().await;
        turn
    }

    async fn dispatch_message(self: Rc<Self>, msg: IncomingMessage) -> Result<(), AppError> {
        // Strada.Core is missing and the setup has not run.
        let core_missing = self
            .strada_deps
            .borrow()
            .as_ref()
            .is_some_and(|d| !d.core_installed);
        if !self.deps_setup_complete.get() && core_missing {
            return start(self.handle_deps_setup(msg)).await;
        }
        let key = setup_prompt_key(&msg.chat_id, &msg.user_id);
        if self.pending_modules_prompt.borrow().contains(&key) {
            return start(self.handle_modules_prompt(msg)).await;
        }
        start(self.process_message(msg)).await
    }

    /// Releases what this instance holds past its useful life. The task resolves once the session
    /// writes its runs started have landed.
    pub fn dispose(&self) -> sb_rt::Task<()> {
        let writes_settled = self.session_manager.dispose();
        self.detach_budget_listener();
        writes_settled
    }

    /// Drops expired sessions and what hangs off them; `max_age_ms` is an hour when not given.
    pub fn cleanup_sessions(&self, max_age_ms: Option<f64>) -> Result<(), AppError> {
        let max_age_ms = max_age_ms.unwrap_or(3_600_000.0);
        let expired = store(self.session_manager.cleanup_sessions(Some(max_age_ms)))?;
        // The profile-touch stamps are keyed by identity, so no session expiry reaches them.
        let now = date_now();
        self.session_manager
            .persist_time_map()
            .borrow_mut()
            .retain(|key, at| !(key.starts_with("touch:") && now - *at > max_age_ms));
        for chat_id in expired {
            // Run-scoped entries hang off the chat id with a NUL.
            let prefix = format!("{chat_id}\u{0}");
            self.ask_user_block_counts
                .borrow_mut()
                .retain(|key, _| *key != chat_id && !key.starts_with(&prefix));
            self.tool_consecutive_errors
                .borrow_mut()
                .retain(|key, _| *key != chat_id && !key.starts_with(&prefix));
        }
        Ok(())
    }

    /// Whether the owner rule refuses this sentence's power to this caller. The verdict is kept
    /// for a minute: a turn reads its sentence twice.
    async fn directive_refused(
        &self,
        caller: ChatCaller,
        prompt: &JsString,
        command: &str,
        args: Vec<String>,
    ) -> Result<bool, AppError> {
        let Some(gate) = self.command_gate.borrow().clone() else {
            return Ok(false);
        };
        let now = date_now();
        self.directive_verdicts
            .borrow_mut()
            .retain(|_, verdict| now - verdict.1 <= 60_000.0);
        let trimmed = JsString::from_units(trim_units(prompt.units()).to_vec()).to_string_lossy();
        let key = [
            caller.chat_id.as_str(),
            caller.user_id.as_deref().unwrap_or(""),
            caller.channel_type.as_deref().unwrap_or(""),
            command,
        ]
        .into_iter()
        .chain(args.iter().map(String::as_str))
        .chain(std::iter::once(trimmed.as_str()))
        .collect::<Vec<_>>()
        .join("\u{0}");
        if let Some(kept) = self.directive_verdicts.borrow().get(&key) {
            return Ok(kept.0);
        }
        let task_command =
            store(TaskCommand::parse(command).ok_or_else(|| format!("unknown command {command}")))?;
        let refused =
            start(async move { gate.command_gate(caller, task_command, args).await }).await?;
        self.directive_verdicts
            .borrow_mut()
            .replace(key, (refused, now));
        Ok(refused)
    }

    /// Applies what the prompt says of the person's language, name, persona, preferences and
    /// autonomy to their profile.
    pub(crate) fn maybe_update_user_profile_from_prompt(
        self: &Rc<Self>,
        chat_id: String,
        profile_key: String,
        prompt: JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let this = self.clone();
        Box::pin(async move {
            let Some(profiles) = this.user_profile_store.clone() else {
                return Ok(());
            };
            if trim_units(prompt.units()).is_empty() {
                return Ok(());
            }
            // A system run's prompt is no chat sentence.
            if let Some(channel) = channel_type.as_deref().filter(|c| !c.is_empty())
                && SYSTEM_RUN_CHANNELS.contains(&channel)
            {
                return Ok(());
            }

            let latest = store(profiles.get_profile(&profile_key))?;
            let latest = latest.map(|p| DirectiveProfile {
                display_name: p.display_name.as_deref().map(JsString::from),
                preferences: p.preferences,
            });
            let mut personas: Vec<JsString> = NATURAL_LANGUAGE_BUILTIN_PERSONAS
                .iter()
                .map(|p| JsString::from(*p))
                .collect();
            if let Some(soul) = &this.soul_loader {
                personas.extend(
                    soul.get_profiles()
                        .iter()
                        .map(|p| JsString::from(p.as_str())),
                );
            }
            let mut updates = js(extract_natural_language_directive_updates(
                latest.as_ref(),
                &prompt,
                Some(&personas),
                None,
                None,
            ))?;
            // The sentences set for anyone what the commands keep for the owner. Turning
            // autonomy off is not asked: it only brings back the caller's own confirmations.
            let caller = ChatCaller {
                chat_id: chat_id.clone(),
                user_id: user_id.clone(),
                channel_type: channel_type.clone().filter(|c| !c.is_empty()),
            };
            if let Some(persona) = updates.active_persona.clone().filter(|p| !p.is_empty()) {
                let refused = this.clone();
                let (caller, prompt) = (caller.clone(), prompt.clone());
                let refused = start(async move {
                    refused
                        .directive_refused(
                            caller,
                            &prompt,
                            "persona",
                            vec!["switch".to_owned(), persona],
                        )
                        .await
                })
                .await?;
                if refused {
                    updates.active_persona = None;
                }
            }
            if updates.autonomous_mode.as_ref().is_some_and(|m| m.enabled) {
                let refused = this.clone();
                let (caller, prompt) = (caller.clone(), prompt.clone());
                let refused = start(async move {
                    refused
                        .directive_refused(caller, &prompt, "autonomous", vec!["on".to_owned()])
                        .await
                })
                .await?;
                if refused {
                    updates.autonomous_mode = None;
                }
            }

            let changes = sb_memory::memory::unified::user_profile_store::ProfileUpdates {
                language: updates.language.clone().filter(|v| !v.is_empty()),
                display_name: updates
                    .display_name
                    .as_ref()
                    .filter(|v| !v.is_empty())
                    .map(JsString::to_string_lossy),
                active_persona: updates.active_persona.clone().filter(|v| !v.is_empty()),
                preferences: updates.preferences.clone().map(Value::Object),
                ..Default::default()
            };
            if changes != Default::default() {
                store(profiles.upsert_profile(&profile_key, &changes))?;
            }

            if let Some(mode) = updates.autonomous_mode {
                store(
                    profiles
                        .set_autonomous_mode(&profile_key, mode.enabled, mode.expires_at)
                        .await,
                )?;
                this.dm_policy.init_from_profile(
                    &chat_id,
                    AutonomousPreferences {
                        autonomous_mode: mode.enabled,
                        autonomous_expires_at: mode.expires_at,
                    },
                    user_id.as_deref(),
                );
            }
            Ok(())
        })
    }

    fn goal_decomposition_deps(self: &Rc<Self>) -> GoalDecompositionDeps {
        let this = self.clone();
        GoalDecompositionDeps {
            goal_decomposer: self.goal_decomposer.clone(),
            active_goal_trees: self.active_goal_trees.clone(),
            session_manager: self.session_manager.clone(),
            monitor_lifecycle: self.monitor_lifecycle.borrow().clone(),
            event_emitter: self.event_emitter.clone(),
            workspace_bus: self.workspace_bus.borrow().clone(),
            goal_storage: self
                .goal_storage
                .borrow()
                .clone()
                .map(|s| s as Rc<dyn GoalTreeSink>),
            record_provider_usage: Rc::new(
                move |provider: &str, usage: Option<&TokenUsage>, on_usage, model: Option<&str>| {
                    if let Err(error) =
                        this.record_provider_usage(provider, usage, on_usage.as_ref(), model)
                        && let Ok(logger) = log()
                    {
                        let mut meta = sb_log::Meta::new();
                        meta.insert("error", error.message);
                        let _ = logger.debug("Provider usage was not recorded", Some(meta));
                    }
                },
            ),
        }
    }

    pub(crate) fn run_proactive_goal_decomposition(
        self: &Rc<Self>,
        opts: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<sb_contracts::agents::agent_state::AgentState, AppError>> {
        let deps = self.goal_decomposition_deps();
        let options = ProactiveOptions {
            conversation_scope: opts.conversation_scope,
            user_message: opts.user_message,
            chat_id: opts.chat_id,
            session: opts.session,
            agent_state: opts.agent_state,
            language: Some(self.default_language.clone()),
            signal: opts.signal,
            on_usage: opts.on_usage,
        };
        Box::pin(async move {
            let decomposed = start(run_proactive_goal_decomposition(deps, options)).await;
            // An async method that returns the helper's promise.
            yield_now().await;
            yield_now().await;
            decomposed.map_err(AgentError::into_app_error)
        })
    }

    pub(crate) fn run_reactive_goal_decomposition(
        self: &Rc<Self>,
        opts: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let deps = self.goal_decomposition_deps();
        let options = ReactiveOptions {
            conversation_scope: opts.conversation_scope,
            chat_id: opts.chat_id,
            session: opts.session,
            response_text: opts.response_text,
            on_usage: opts.on_usage,
        };
        Box::pin(async move {
            let decomposed = start(run_reactive_goal_decomposition(deps, options)).await;
            // An async method that returns the helper's promise.
            yield_now().await;
            yield_now().await;
            decomposed.map_err(AgentError::into_app_error)
        })
    }

    /// Reindexes the file an edit or write named. Staleness is recoverable: a failure of the
    /// reindex is swallowed.
    pub(super) async fn maybe_fire_vault_write_hook(
        self: Rc<Self>,
        tool_name: String,
        input: Value,
    ) -> Result<(), AppError> {
        let Some(registry) = &self.vault_registry else {
            return Ok(());
        };
        if !["edit", "write", "file_edit", "file_write"]
            .contains(&sb_js::to_lower_case(&tool_name).as_str())
        {
            return Ok(());
        }
        let Some(path) = write_tool_path(&input) else {
            return Ok(());
        };
        if self.vault_write_hook.borrow().is_none() {
            let target = VaultDirectory::list(registry)?
                .into_iter()
                .find(|v| v.kind() == VaultKind::UnityProject);
            let Some(target) = target else {
                return Ok(());
            };
            // The import of the hook's module.
            yield_now().await;
            *self.vault_write_hook.borrow_mut() = Some(Rc::new(WriteHook {
                vault: Rc::new(Reindexing(target)),
                budget_ms: self.vault_write_hook_budget_ms,
                logger: None,
            }));
        }
        let hook = self.vault_write_hook.borrow().clone();
        if let Some(hook) = hook {
            let _ = start(async move { hook.after_write(&path).await }).await;
        }
        Ok(())
    }

    /// The injected agent-core clock.
    pub fn get_agent_core_clock(&self) -> Rc<dyn Clock> {
        self.agent_core_clock.clone()
    }

    /// A fresh session for one run, from the request's content, so that parallel runs on one
    /// chat never share one.
    pub(crate) fn build_fresh_run_session(
        &self,
        request: &AgentRunSetupInput,
        query_text: &JsString,
        supports_vision: bool,
    ) -> Result<SessionRef, AppError> {
        let content = match request.user_content.clone().flatten() {
            Some(content) => content,
            None => {
                let text = if query_text.is_empty() {
                    JsString::from(DEFAULT_IMAGE_PROMPT)
                } else {
                    query_text.clone()
                };
                build_user_content(&text, request.attachments.as_deref(), supports_vision)
            }
        };
        let fresh = fresh_run_session(user_content_value(&content));
        Ok(Rc::new(std::cell::RefCell::new(Session {
            messages: fresh.messages,
            visible_messages: Some(fresh.visible_messages),
            last_activity: fresh.last_activity,
            ..Session::default()
        })))
    }
}

impl AgentCoreHooks for EngineShell {
    fn get_agent_core_clock(&self) -> Result<Rc<dyn Clock>, AppError> {
        Ok(self.0.get_agent_core_clock())
    }

    fn create_agent_core_port(&self) -> Result<AgentCorePort, AppError> {
        create_agent_core_port(Rc::new(EngineShell(self.0.clone())))
    }
}

impl RunnerHostOrchestrator for EngineShell {
    fn agent_core_hooks(&self) -> Option<&dyn AgentCoreHooks> {
        Some(self)
    }
}
