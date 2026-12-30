//! One chat message, taken in and run: the offers it may answer, the gates before the model,
//! what it teaches, the interactive run, and what is written when the run ends.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_contracts::channels::channel_core_interface::supports_rich_messaging;
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::types::{
    CorrectionRecord, ErrorCategory, ErrorDetails, FeedbackSource, TrajectoryOutcome,
    TrajectoryStep, TrajectoryStepResult,
};
use sb_engine::agent_core::runner::{AgentRunRequest, IOStrategy, RunnerMode, select_agent_runner};
use sb_goals::goals::goal_resume::{format_resume_prompt, prepare_tree_for_resume};
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsString, trim_units};
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_learning::learning::feedback::correction_detector::{AgentTurn, CorrectionDetector};
use sb_learning::learning::feedback::teaching_parser::TeachingParser;
use sb_learning::learning::feedback::teaching_scope::{
    authorized_teaching_scope, may_teach_for_everyone,
};
use sb_learning::learning::pipeline::learning_pipeline::TrajectoryRecord;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, resolve_autonomous_mode_with_default,
};
use sb_prompt::agents::orchestrator_text_utils::identity::{
    resolve_conversation_owner, resolve_conversation_scope, resolve_identity_key,
};
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, get_recommended_max_messages,
};
use sb_rt::{AbortController, AbortSignal, Task, date_now, set_interval, start, yield_now};
use sb_security::security::dm_policy::AutonomousPreferences;
use sb_security::security::prompt_injection::sanitize_prompt_injection;
use sb_session::agents::message::{Message, to_contract};
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_values::agents::autonomy::terminal_outcome::is_failed_terminal_key;
use sb_values::utils::error_messages::{Thrown as Raised, classify_error_message};

use super::shell_turn::user_content_value;
use super::tool_execution::log;
use super::{EngineShell, Orchestrator, TYPING_INTERVAL_MS, build_user_content};

fn app<E: std::fmt::Display>(error: E) -> AppError {
    AppError::new(error.to_string())
}

fn warn(message: &str, members: &[(&str, String)]) {
    if let Ok(logger) = log() {
        let mut meta = sb_log::Meta::new();
        for (key, value) in members {
            meta.insert(*key, value.as_str());
        }
        let _ = logger.warn(message, Some(meta));
    }
}

/// `text.toLowerCase().trim().replace(/[\s.!?]+$/, "")`.
fn resume_word(text: &JsString) -> Vec<u16> {
    let lower = sb_js::to_lower_case(&text.to_string_lossy());
    let mut units: Vec<u16> = trim_units(&lower.encode_utf16().collect::<Vec<_>>()).to_vec();
    while let Some(last) = units.last().copied() {
        let punctuation = b".!?".iter().any(|p| last == u16::from(*p));
        if !punctuation && !trim_units(&[last]).is_empty() {
            break;
        }
        units.pop();
    }
    units
}

/// The number of `/^resume\s*#?\s*(\d+)$/`.
fn resume_pick(word: &[u16]) -> Option<String> {
    let source: Vec<u16> = r"^resume\s*#?\s*(\d+)$".encode_utf16().collect();
    let found = RegExp::new(&source, "").ok()?.exec(word)?;
    let (start, end) = (*found.captures.get(1)?)?;
    Some(String::from_utf16_lossy(&word[start..end]))
}

/// The role and content of a session message, as the correction detector reads them.
fn agent_turn(message: &Message) -> AgentTurn {
    AgentTurn {
        role: message
            .get("role")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
            .unwrap_or_default(),
        content: sb_session::agents::message::content(message).clone(),
    }
}

/// A message sent on the tail of the renders before it.
struct RenderTail {
    orchestrator: Rc<Orchestrator>,
    chat_id: String,
    session: SessionRef,
    tail: RefCell<Task<()>>,
}

impl RenderTail {
    /// A transient status goes to a notice and is not recorded in the transcript.
    fn enqueue(&self, text: JsString, transient: bool) {
        let before = self.tail.borrow().clone();
        let orchestrator = self.orchestrator.clone();
        let (chat_id, session) = (self.chat_id.clone(), self.session.clone());
        let next = start(async move {
            before.await;
            let sessions = orchestrator.session_manager.clone();
            let sent = super::returned(async move {
                let sent = if transient {
                    sessions
                        .send_visible_assistant_notice(&chat_id, &session, &text)
                        .await
                } else {
                    sessions
                        .send_visible_assistant_markdown(&chat_id, &session, &text, None)
                        .await
                };
                sent.map_err(|e| (chat_id, e.to_string()))
            })
            .await;
            // `then` settles before the `catch` behind it does.
            yield_now().await;
            if let Err((chat_id, error)) = sent {
                warn(
                    "v2 interactive resilience render failed",
                    &[("chatId", chat_id), ("error", error)],
                );
            }
        });
        *self.tail.borrow_mut() = next;
    }
}

/// The interactive channel's side of a run. The port renders the answer during the run, so
/// there is nothing to deliver at its end; nobody cancels an interactive turn.
struct InteractiveIo {
    orchestrator: Rc<Orchestrator>,
    language: String,
    renders: Rc<RenderTail>,
    signal: AbortSignal,
}

impl IOStrategy for InteractiveIo {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Interactive
    }

    fn on_event(&self, event: ProgressInput) -> Result<(), sb_rt::Thrown> {
        let ProgressInput::Event(event) = event else {
            return Ok(());
        };
        self.orchestrator
            .render_interactive_resilience_event(&event, &self.language, &mut |text, transient| {
                self.renders.enqueue(text, transient)
            })
            .map_err(|error| sb_rt::Thrown(error.message))
    }

    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }

    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

/// How the run ended, as the teardown reads it.
#[derive(Default)]
struct Ending {
    failed: bool,
    completed: bool,
    terminal_key: Option<&'static str>,
}

impl Orchestrator {
    pub(crate) async fn process_message(
        self: Rc<Self>,
        msg: IncomingMessage,
    ) -> Result<(), AppError> {
        let chat_id = msg.chat_id.clone();
        let user_id = msg.user_id.clone();
        let conversation_id = msg.conversation_id.clone();
        let text = app_js(sanitize_prompt_injection(msg.text.clone()))?;
        let conversation_scope = resolve_conversation_scope(&chat_id, conversation_id.as_deref());
        // A run a parent goal fanned out joins its episode: monitor events only.
        let monitor_scope = msg
            .monitor_scope
            .as_deref()
            .map(sb_js::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let is_monitor_root = monitor_scope
            .as_ref()
            .is_none_or(|s| *s == conversation_scope);

        {
            let mut meta = sb_log::Meta::new();
            meta.insert("chatId", chat_id.as_str());
            meta.insert("userId", user_id.as_str());
            meta.insert("textLength", text.len() as f64);
            meta.insert("channel", msg.channel_type.as_str());
            log()?
                .info("Processing message", Some(meta))
                .map_err(|e| AppError::new(e.message))?;
        }

        let sessions = self.session_manager.clone();
        let session = sessions.get_or_create_session(&chat_id).map_err(app)?;

        if self
            .answer_resume_offer(&chat_id, &conversation_scope, &session, &text)
            .await?
        {
            return Ok(());
        }

        if let Some(limiter) = self.rate_limiter.clone() {
            let check = app_js(limiter.check_message_rate(&user_id))?;
            if !check.allowed {
                let mut meta = vec![("userId", user_id.clone())];
                if let Some(reason) = &check.reason {
                    meta.push(("reason", reason.clone()));
                }
                warn("Rate limited", &meta);
                let reason = check.reason.unwrap_or_else(|| "undefined".to_owned());
                let retry = check
                    .retry_after_ms
                    .filter(|ms| *ms != 0.0 && !ms.is_nan())
                    .map(|ms| {
                        format!(
                            " Please try again in {} seconds.",
                            sb_js::number::number_to_string((ms / 1000.0).ceil())
                        )
                    })
                    .unwrap_or_default();
                sessions.append_visible_user_message(&session, Value::String(text.clone()));
                let notice = JsString::from(format!("{reason}{retry}"));
                return self.send_text(&chat_id, &session, notice).await;
            }
        }

        if let Some(metrics) = &self.metrics {
            metrics.record_message();
            metrics.set_active_sessions(sessions.sessions.borrow().len() as f64);
        }

        let identity_key = resolve_identity_key(
            &chat_id,
            Some(&user_id),
            conversation_id.as_deref(),
            self.user_profile_store.as_deref().map(|s| s as _),
            Some(msg.channel_type.as_str()),
        )
        .map_err(app)?;
        // Only the person who asked for the plan can approve it.
        let cleared = app_js(self.interaction_policy.0.borrow_mut().note_user_message(
            &chat_id,
            &text,
            &identity_key,
        ))?;
        if let Some(review) = cleared {
            let mut meta = sb_log::Meta::new();
            meta.insert("chatId", chat_id.as_str());
            meta.insert("userId", user_id.as_str());
            meta.insert("reason", Value::String(review.reason));
            log()?
                .info(
                    "Cleared pending plan review after explicit user approval",
                    Some(meta),
                )
                .map_err(|e| AppError::new(e.message))?;
        }

        {
            let mut session = session.borrow_mut();
            session.last_activity = date_now();
            session.conversation_scope = Some(Value::from(conversation_scope.as_str()));
            if session.mixed_participants != Some(true) {
                let held = session
                    .profile_key
                    .as_ref()
                    .and_then(Value::as_str)
                    .filter(|k| !k.is_empty())
                    .map(JsString::to_string_lossy);
                match held {
                    None => session.profile_key = Some(Value::from(identity_key.as_str())),
                    Some(held) if held != identity_key => {
                        session.profile_key = None;
                        session.mixed_participants = Some(true);
                    }
                    Some(_) => {}
                }
            }
            // A chat more than one person has spoken in belongs to none of them.
            session.memory_owner_id = if session.mixed_participants == Some(true) {
                None
            } else {
                resolve_conversation_owner(Some(&user_id), conversation_id.as_deref())
            };
        }

        // `lastSeenAt`, at most once a minute.
        if let Some(store) = &self.user_profile_store {
            let stamp = format!("touch:{identity_key}");
            let last = sessions
                .persist_time_map()
                .borrow()
                .get(&stamp)
                .copied()
                .unwrap_or(0.0);
            if date_now() - last > 60_000.0 {
                store.touch_last_seen(&identity_key).map_err(app)?;
                sessions
                    .persist_time_map()
                    .borrow_mut()
                    .replace(stamp, date_now());
            }
        }

        if let Some(store) = self.user_profile_store.clone() {
            let key = identity_key.clone();
            let defaults = AutonomousDefaultOptions {
                enabled: self.autonomous_default_enabled,
                hours: self.autonomous_default_hours,
                now: None,
            };
            let state = start(async move {
                resolve_autonomous_mode_with_default(store.as_ref(), &key, Some(defaults))
                    .await
                    .map_err(|e| AppError::new(e.to_string()))
            })
            .await;
            // A failed restoration leaves the chat as it was.
            if let Ok(state) = state {
                self.dm_policy.init_from_profile(
                    &chat_id,
                    AutonomousPreferences {
                        autonomous_mode: state.enabled,
                        autonomous_expires_at: state.expires_at.filter(|_| state.enabled),
                    },
                    Some(&user_id),
                );
            }
        }

        {
            let update = self.maybe_update_user_profile_from_prompt(
                chat_id.clone(),
                identity_key.clone(),
                text.clone(),
                Some(user_id.clone()),
                Some(msg.channel_type.as_str().to_owned()),
            );
            start(update).await?;
        }

        self.learn_from_sentence(&text, &user_id, &session).await;

        let provider = self.provider_manager.get_provider(&identity_key)?;
        let supports_vision = provider.capabilities().vision;
        let user_content = build_user_content(&text, msg.attachments.as_deref(), supports_vision);
        sessions.append_visible_user_message(&session, user_content_value(&user_content));

        // The history is trimmed to the provider's window, and what goes is kept in memory.
        let info = self.provider_manager.get_active_info(&identity_key)?;
        let provider_name = info
            .as_ref()
            .and_then(|i| i.provider_name.clone())
            .unwrap_or_else(|| provider.name().to_owned());
        let model = info.and_then(|i| i.model);
        let capabilities = self
            .provider_manager
            .get_provider_capabilities(&provider_name, model.as_deref())?;
        let max_messages = get_recommended_max_messages(
            &provider_name,
            model.as_deref(),
            self.model_intelligence.as_deref(),
            capabilities.as_ref().map(CapabilityView::Full),
            Some(&provider_name),
        );
        let trimmed = sessions
            .trim_session(&session, max_messages as usize)
            .map_err(app)?;
        if !trimmed.is_empty() {
            self.persist(&chat_id, trimmed).await?;
        }

        // A root run opens or continues its own episode; a re-scoped run joins the parent's.
        let monitor = self.monitor_lifecycle.borrow().clone();
        if let Some(monitor) = &monitor {
            let scope = conversation_scope.clone();
            if is_monitor_root {
                monitor.request_start(scope, text.to_string_lossy(), None)?;
            } else {
                monitor.join_episode(scope, text.to_string_lossy(), monitor_scope.clone())?;
            }
        }

        // The typing indicator, on channels that have one.
        let channel: Rc<dyn super::OrchestratorChannel> = self.channel.clone();
        let rich: &dyn Channel = channel.as_ref();
        let typing = supports_rich_messaging(Some(rich)).is_some().then(|| {
            let (channel, chat_id) = (channel.clone(), chat_id.clone());
            set_interval(TYPING_INTERVAL_MS, move || {
                let (channel, chat_id) = (channel.clone(), chat_id.clone());
                start(async move {
                    let channel: &dyn Channel = channel.as_ref();
                    let Some(rich) = supports_rich_messaging(Some(channel)) else {
                        return;
                    };
                    if let Err(error) = rich.send_typing_indicator(&chat_id).await
                        && let Ok(logger) = log()
                    {
                        let mut meta = sb_log::Meta::new();
                        meta.insert("chatId", chat_id.as_str());
                        meta.insert("error", error.message);
                        let _ = logger.error("Failed to send typing indicator", Some(meta));
                    }
                });
            })
        });

        let mut ending = Ending::default();
        let ran = self
            .run_interactive(&msg, &identity_key, &session, &text, &mut ending)
            .await;
        let mut thrown = None;
        if let Err(error) = ran {
            if let Ok(logger) = log() {
                let mut meta = sb_log::Meta::new();
                meta.insert("chatId", chat_id.as_str());
                meta.insert("error", error.message.as_str());
                let _ = logger.error("Agent loop error", Some(meta));
            }
            ending.failed = true;
            let message = JsString::from(error.message.as_str());
            match app_js(classify_error_message(Raised::Error(&message))) {
                Ok(classified) => {
                    if let Err(error) = self.send_text(&chat_id, &session, classified).await {
                        thrown = Some(error);
                    }
                }
                Err(error) => thrown = Some(error),
            }
        }

        let failed_key = is_failed_terminal_key(ending.terminal_key);
        sb_goals::tasks::checkpoint_replay::note_replayed_run(
            ending.completed && !ending.failed && !failed_key,
        );
        // Only the root run ends the episode; a re-scoped run settles its own card.
        if let Some(monitor) = self.monitor_lifecycle.borrow().clone() {
            let scope = resolve_conversation_scope(&chat_id, conversation_id.as_deref());
            if is_monitor_root {
                monitor.request_end(scope, Some(ending.failed || failed_key), None)?;
            } else {
                monitor.join_episode_end(scope, Some(false), monitor_scope)?;
            }
        }
        if let Some(typing) = &typing {
            typing.clear();
        }
        if let Some(rich) = supports_rich_messaging(Some(rich)) {
            rich.send_typing_stop(&chat_id);
        }
        // The conversation is persisted, forced so that no message is lost.
        let visible = sessions.get_visible_transcript(&session);
        let last = visible[visible.len().saturating_sub(10)..].to_vec();
        self.persist(&chat_id, last).await?;
        // Every tenth message, a summary.
        if let Some(summarizer) = self.session_summarizer.clone()
            && !visible.is_empty()
            && visible.len().is_multiple_of(10)
        {
            let key = session
                .borrow()
                .profile_key
                .as_ref()
                .and_then(Value::as_str)
                .map_or_else(|| chat_id.clone(), JsString::to_string_lossy);
            let messages = visible.iter().map(|m| to_contract(m)).collect();
            let summary =
                sb_session::agents::orchestrator_session_manager::SessionSummarizer::
                    summarize_and_update_profile(summarizer.as_ref(), key, messages);
            start(async move {
                // A failed periodic summary is not fatal.
                let _ = summary.await;
            });
        }
        thrown.map_or(Ok(()), Err)
    }

    async fn send_text(
        self: &Rc<Self>,
        chat_id: &str,
        session: &SessionRef,
        text: JsString,
    ) -> Result<(), AppError> {
        let sessions = self.session_manager.clone();
        let (chat_id, session) = (chat_id.to_owned(), session.clone());
        start(async move {
            sessions
                .send_visible_assistant_text(&chat_id, &session, &text)
                .await
                .map_err(app)
        })
        .await
    }

    async fn send_markdown(
        self: &Rc<Self>,
        chat_id: &str,
        session: &SessionRef,
        text: JsString,
    ) -> Result<(), AppError> {
        let sessions = self.session_manager.clone();
        let (chat_id, session) = (chat_id.to_owned(), session.clone());
        start(async move {
            sessions
                .send_visible_assistant_markdown(&chat_id, &session, &text, None)
                .await
                .map_err(app)
        })
        .await
    }

    /// `await persistSessionToMemory(chatId, messages, true)`.
    async fn persist(
        self: &Rc<Self>,
        chat_id: &str,
        messages: Vec<Message>,
    ) -> Result<(), AppError> {
        let write = self
            .session_manager
            .persist_session_to_memory(chat_id, &messages, true, None, None)
            .map_err(app)?;
        write.await.map_err(app)
    }

    /// The offer to resume interrupted goal trees. Whether this message was an answer to it,
    /// which ends the turn.
    async fn answer_resume_offer(
        self: &Rc<Self>,
        chat_id: &str,
        conversation_scope: &str,
        session: &SessionRef,
        text: &JsString,
    ) -> Result<bool, AppError> {
        let sessions = self.session_manager.clone();
        let trees = sessions.take_pending_resume_trees(conversation_scope, chat_id);
        if trees.is_empty() {
            return Ok(false);
        }
        let resume_prompt = app_js(format_resume_prompt(&trees))?;
        let with = |tail: &str| {
            let mut units = resume_prompt.units().to_vec();
            units.extend(tail.encode_utf16());
            JsString::from_units(units)
        };
        let word = resume_word(text);
        let said = String::from_utf16_lossy(&word);
        // "Resume #N": N is the "Tree N" the prompt printed for this same list.
        let pick = resume_pick(&word);
        let picked = pick.as_ref().and_then(|digits| {
            let index = sb_js::number::to_number(digits) - 1.0;
            (index >= 0.0 && index < trees.len() as f64).then_some(index as usize)
        });
        let count = trees.len();
        if let (Some(number), None) = (&pick, picked) {
            sessions.append_visible_user_message(session, Value::String(text.clone()));
            sessions.restore_pending_resume_trees(conversation_scope, trees);
            let range = if count == 1 {
                "reply \"Resume\" or \"Discard\"".to_owned()
            } else {
                format!("reply with a number from 1 to {count}")
            };
            let answer = with(&format!(
                "\n\nThere is no tree #{number} on offer: {range}."
            ));
            self.send_markdown(chat_id, session, answer).await?;
            return Ok(true);
        }
        if pick.is_some() || said == "resume" || said == "resume all" {
            sessions.append_visible_user_message(session, Value::String(text.clone()));
            self.send_markdown(chat_id, session, resume_prompt.clone())
                .await?;
            let (resuming, remaining) = match picked {
                Some(index) => {
                    let mut remaining = trees.clone();
                    let one = remaining.remove(index);
                    (vec![one], remaining)
                }
                None => (trees, Vec::new()),
            };
            sessions.restore_pending_resume_trees(conversation_scope, remaining.clone());
            for tree in &resuming {
                let prepared = prepare_tree_for_resume(tree);
                self.active_goal_trees
                    .borrow_mut()
                    .replace(tree.session_id.clone(), prepared.clone());
                // Persisted, so a crash during the resume does not start from stale rows.
                let storage = self.goal_storage.borrow().clone();
                if let Some(storage) = storage
                    && let Err(error) = storage.upsert_tree(&prepared, Some("executing"))
                {
                    warn(
                        "Could not persist the resumed goal tree",
                        &[
                            ("rootId", tree.root_id.to_string()),
                            ("error", error.to_string()),
                        ],
                    );
                }
            }
            // The trees left on offer are numbered afresh, so the new numbers are shown.
            let answer = match &pick {
                None => JsString::from("Resuming interrupted goal trees..."),
                Some(number) if remaining.is_empty() => {
                    JsString::from(format!("Resuming interrupted goal tree #{number}..."))
                }
                Some(number) => {
                    let mut units: Vec<u16> =
                        format!("Resuming interrupted goal tree #{number}...\n\n")
                            .encode_utf16()
                            .collect();
                    units.extend_from_slice(app_js(format_resume_prompt(&remaining))?.units());
                    JsString::from_units(units)
                }
            };
            self.send_markdown(chat_id, session, answer).await?;
            return Ok(true);
        }
        if said == "discard" || said == "discard all" {
            sessions.append_visible_user_message(session, Value::String(text.clone()));
            self.send_markdown(chat_id, session, resume_prompt.clone())
                .await?;
            let (mut removed, mut failed) = (0, 0);
            let storage = self.goal_storage.borrow().clone();
            for tree in &trees {
                let Some(storage) = &storage else {
                    break;
                };
                match storage.delete_tree(tree.root_id.as_ref()) {
                    Ok(()) => removed += 1,
                    Err(error) => {
                        failed += 1;
                        warn(
                            "Could not delete a discarded goal tree",
                            &[
                                ("rootId", tree.root_id.to_string()),
                                ("error", error.to_string()),
                            ],
                        );
                    }
                }
            }
            let outcome = if self.goal_storage.borrow().is_none() {
                format!(
                    "Interrupted goal trees dropped for this session only: no goal storage is attached, so {count} tree(s) will be detected again at the next boot."
                )
            } else if failed == 0 {
                format!(
                    "Interrupted goal trees discarded: {removed} tree(s) removed from goal storage."
                )
            } else {
                format!(
                    "Interrupted goal trees partially discarded: {removed} removed, {failed} could not be deleted and will be detected again at the next boot."
                )
            };
            self.send_markdown(chat_id, session, JsString::from(outcome))
                .await?;
            return Ok(true);
        }
        // Neither word: the offer stays, and is made once per scope.
        sessions.restore_pending_resume_trees(conversation_scope, trees);
        if !self
            .resume_offer_shown
            .borrow()
            .contains(conversation_scope)
        {
            self.resume_offer_shown
                .borrow_mut()
                .insert(conversation_scope.to_owned());
            let stays = if count > 1 { "s stay" } else { " stays" };
            let offer = with(&format!(
                "\n\n(Your message is being handled as usual; the interrupted goal tree{stays} on offer until you reply **resume** or **discard**.)"
            ));
            self.send_markdown(chat_id, session, offer).await?;
        }
        Ok(false)
    }

    /// An explicit teaching, and a correction of what the agent just did. Neither failure
    /// stops the turn.
    async fn learn_from_sentence(
        self: &Rc<Self>,
        text: &JsString,
        user_id: &str,
        session: &SessionRef,
    ) {
        let Some(pipeline) = self.learning_pipeline.clone() else {
            return;
        };
        let lossy = text.to_string_lossy();
        if TeachingParser::is_teaching_intent(&lossy) {
            let parsed = TeachingParser::parse(&lossy);
            // Only who may configure the instance sets a rule that reaches everyone.
            let scope = authorized_teaching_scope(parsed.scope.clone(), || {
                may_teach_for_everyone(Some(user_id))
            });
            let content = JsString::from(parsed.content.as_str());
            let taught = pipeline.teach_explicit(&content, scope.clone(), Some(user_id));
            yield_now().await;
            match taught {
                Ok(_) => {
                    if let Ok(logger) = log() {
                        let mut meta = sb_log::Meta::new();
                        meta.insert("userId", user_id);
                        meta.insert("scope", scope.as_str());
                        if let Some(requested) = &parsed.scope {
                            meta.insert("requestedScope", requested.as_str());
                        }
                        meta.insert("contentLength", sb_js::len16(&parsed.content) as f64);
                        let _ = logger.debug("Teaching intent processed", Some(meta));
                    }
                }
                Err(error) => warn(
                    "Teaching intent processing failed",
                    &[("error", error.to_string())],
                ),
            }
        }

        // A correction is about the agent's last turn; read before this turn is appended.
        if CorrectionDetector::is_correction(&lossy) {
            let turns: Vec<AgentTurn> = session.borrow().messages.iter().map(agent_turn).collect();
            if let Some(original) = CorrectionDetector::last_agent_text(&turns) {
                let record = CorrectionRecord {
                    original,
                    corrected: text.clone(),
                    source: FeedbackSource::NaturalLanguage,
                    user_id: Some(user_id.to_owned()),
                    instinct_ids: None,
                };
                let recorded = pipeline.record_correction(record);
                match start(async move { recorded.await.map_err(|e| e.to_string()) }).await {
                    Ok(()) => {
                        if let Ok(logger) = log() {
                            let mut meta = sb_log::Meta::new();
                            meta.insert("userId", user_id);
                            meta.insert("correctedLength", text.len() as f64);
                            let _ = logger.debug("Correction intent processed", Some(meta));
                        }
                    }
                    Err(error) => warn("Correction intent processing failed", &[("error", error)]),
                }
            }
        }
    }

    /// The interactive run of the agent-core spine. The port renders the answer as it goes.
    async fn run_interactive(
        self: &Rc<Self>,
        msg: &IncomingMessage,
        identity_key: &str,
        session: &SessionRef,
        text: &JsString,
        ending: &mut Ending,
    ) -> Result<(), AppError> {
        let runner = select_agent_runner(&EngineShell(self.clone()), RunnerMode::Interactive)?;
        let language = match &self.user_profile_store {
            Some(store) => store
                .get_profile(identity_key)
                .map_err(app)?
                .map(|p| p.language),
            None => None,
        }
        .unwrap_or_else(|| self.default_language.clone());
        let renders = Rc::new(RenderTail {
            orchestrator: self.clone(),
            chat_id: msg.chat_id.clone(),
            session: session.clone(),
            tail: RefCell::new({
                let settled = Task::pending();
                settled.settle(());
                settled
            }),
        });
        let io: Rc<dyn IOStrategy> = Rc::new(InteractiveIo {
            orchestrator: self.clone(),
            language,
            renders: renders.clone(),
            signal: AbortController::new().signal().clone(),
        });
        let last = self
            .session_manager
            .extract_last_user_message(session)
            .map_err(app)?;
        let request = AgentRunRequest {
            prompt: if last.is_empty() { text.clone() } else { last },
            chat_id: msg.chat_id.clone(),
            channel_type: msg.channel_type.as_str().to_owned(),
            conversation_id: msg.conversation_id.clone(),
            user_id: Some(msg.user_id.clone()),
            instinct_owner: None,
            task_run_id: None,
            attachments: msg.attachments.clone(),
            user_content: None,
            assigned_provider: None,
            assigned_model: None,
            parent_metric_id: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: None,
            on_usage: None,
            interactive_session: Some(Rc::new(session.clone())),
            max_epochs: None,
            parent_clock_view: None,
            child_budget: None,
        };
        let run = runner.run(request, io);
        let result = start(run).await?;
        ending.terminal_key = self
            .map_terminal_reason_to_message_key(result.reason.as_deref(), Some(result.status))
            .map(|key| key.as_str());
        ending.completed =
            result.status == sb_engine::agent_core::runner::TerminalStatus::Completed;
        // The renders drain before the transcript is persisted.
        let tail = renders.tail.borrow().clone();
        tail.await;
        Ok(())
    }

    /// The run's trajectory with the steps it took, recorded at its terminal.
    pub(crate) fn record_in_run_trajectory_credit(
        &self,
        credit: sb_engine::agent_core::engine::port::TrajectoryCredit,
    ) -> Result<(), AppError> {
        let Some(pipeline) = &self.learning_pipeline else {
            return Ok(());
        };
        // A run that took no step adds nothing to the route-level row.
        if credit.step_results.is_empty() {
            return Ok(());
        }
        let context = self.get_task_execution_context();
        let task_run_id = context.as_ref().and_then(|c| c.task_run_id.clone());

        // W8-19: trajectory-level credit, only for a clean successful run; this run's
        // participating set, read before the caller deletes it.
        let applied: Vec<String> =
            if pipeline.is_trajectory_level_credit_enabled() && credit.success {
                self.current_session_instinct_ids
                    .borrow()
                    .get(&instinct_scope_key(&credit.chat_id, task_run_id.as_deref()))
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

        let steps: Vec<TrajectoryStep> = credit
            .step_results
            .iter()
            .enumerate()
            .map(|(i, step)| trajectory_step(i, step))
            .collect();
        let errors = credit.step_results.iter().filter(|s| !s.success).count() as f64;
        let outcome = TrajectoryOutcome {
            success: credit.success,
            final_output: None,
            total_steps: steps.len() as f64,
            had_errors: errors > 0.0,
            error_count: errors,
            duration_ms: 0.0,
            completion_rate: 1.0,
            replay_context: None,
            read_from: Object::new(),
        };
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = &self.test_hooks.record_trajectory {
            hook();
        }
        pipeline
            .record_trajectory(TrajectoryRecord {
                session_id: credit.session_id,
                chat_id: Some(credit.chat_id),
                // The run's own id, not the route-level one.
                task_run_id,
                user_id: context.as_ref().and_then(|c| c.user_id.clone()),
                // The project, not a delegate's lease, which no read would match.
                project_id: Some(self.source_project_path.clone()),
                task_description: credit.task_description,
                steps,
                outcome,
                // W8-19: the pipeline credits only the disjoint complement.
                applied_instinct_ids: Some(applied).filter(|ids| !ids.is_empty()),
            })
            .map_err(app)
    }
}

fn app_js<T>(result: Result<T, sb_js::JsError>) -> Result<T, AppError> {
    result.map_err(app)
}

/// The minimal step a row needs: input and duration only fill the shape.
fn trajectory_step(index: usize, step: &StepResult) -> TrajectoryStep {
    TrajectoryStep {
        step_number: (index + 1) as f64,
        tool_name: step.tool_name.clone(),
        input: Object::new(),
        result: if step.success {
            TrajectoryStepResult::Success {
                output: step.summary.clone(),
                data: None,
            }
        } else {
            TrajectoryStepResult::Error {
                error: Box::new(ErrorDetails {
                    code: None,
                    category: ErrorCategory::Unknown,
                    message: step.summary.clone(),
                    file: None,
                    line: None,
                    stack_trace: None,
                    suggested_fixes: None,
                    read_from: Object::new(),
                }),
            }
        },
        timestamp: step.timestamp,
        duration_ms: 0.0,
        applied_instinct_id: None,
        context: None,
        read_from: Object::new(),
    }
}
