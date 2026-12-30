//! Blocked tasks and checkpoints: resubmission, resume and the checkpoint writers.

use std::rc::Rc;

use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::{
    CheckpointStore, ReplayStart, observe_replay, restore_failed_replay,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Meta;
use sb_prompt::agents::orchestrator_text_utils::identity::{
    IdentityLinkResolver, resolve_identity_key,
};
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage};
use sb_rt::{date_now, detach, start, yield_now};
use sb_turn::agents::orchestrator_runtime_utils::reflection::decision::{
    QuotaHealthView, is_quota_stop,
};
use sb_turn::agents::orchestrator_write_gate::in_chat_lineage;
use sb_values::agents::autonomy::terminal_outcome::{RunStatus, terminal_message_key_of};
use sb_values::agents::resilience_messages::MessageKey;
use sb_values::tasks::interruption::SUPERSEDED_BY_RETRY;

use super::Orchestrator;
use crate::error::AgentError;

/// `{ status, reason? }` of a resubmission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resubmission {
    Submitted,
    NotFound { reason: String },
    Error { reason: String },
}

/// What a checkpoint written during a run holds.
#[derive(Clone, Default)]
pub struct CheckpointParams {
    pub task_id: String,
    pub chat_id: String,
    pub user_id: Option<String>,
    pub channel_type: Option<String>,
    pub conversation_id: Option<String>,
    pub last_user_message: JsString,
    pub touched_files: Vec<JsString>,
}

fn checkpoint(params: &CheckpointParams, stage: CheckpointStage) -> Object {
    let mut object = Object::new();
    object.insert("taskId", JsString::from(params.task_id.as_str()));
    object.insert("chatId", JsString::from(params.chat_id.as_str()));
    let optional = [
        ("userId", &params.user_id),
        ("channelType", &params.channel_type),
        ("conversationId", &params.conversation_id),
    ];
    for (key, value) in optional {
        if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
            object.insert(key, JsString::from(value));
        }
    }
    object.insert("timestamp", date_now());
    object.insert("stage", stage.as_str());
    object.insert("lastUserMessage", params.last_user_message.clone());
    let touched: Vec<JsString> = params.touched_files.iter().take(100).cloned().collect();
    object.insert("touchedFiles", touched);
    object
}

fn refused(reason: &str) -> ReplayStart {
    ReplayStart::Error {
        reason: Some(reason.to_owned()),
    }
}

/// Lets the chat be resumed again however the resume ends.
struct InFlight {
    orchestrator: Rc<Orchestrator>,
    chat_id: String,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.orchestrator
            .resume_in_flight
            .borrow_mut()
            .remove(&self.chat_id);
    }
}

fn error_meta(chat_id: Option<&str>, task_id: &JsString, message: &str) -> Meta {
    let mut meta = Meta::new();
    if let Some(chat_id) = chat_id {
        meta.insert("chatId", chat_id);
    }
    meta.insert("taskId", task_id.clone());
    meta.insert("error", message);
    meta
}

impl Orchestrator {
    /// Submits the prompt of a blocked task again, as a message of its person.
    pub fn resubmit_blocked_task(
        self: &Rc<Self>,
        task_id: &str,
        user_id: Option<&str>,
    ) -> Resubmission {
        match self.try_resubmit(task_id, user_id) {
            Ok(outcome) => outcome,
            Err(error) => Resubmission::Error {
                reason: error.message(),
            },
        }
    }

    fn try_resubmit(
        self: &Rc<Self>,
        task_id: &str,
        user_id: Option<&str>,
    ) -> Result<Resubmission, AgentError> {
        let task_manager = self.task_manager.borrow().clone();
        let blocked = match &task_manager {
            Some(manager) => manager.get_status(task_id.to_owned())?,
            None => None,
        };
        let Some(blocked) = blocked.filter(|task| task.status == TaskStatus::Blocked) else {
            return Ok(Resubmission::NotFound {
                reason: format!("task {task_id} is not blocked"),
            });
        };
        let caller = user_id.filter(|u| !u.is_empty());
        let owner = blocked.user_id.as_deref().filter(|u| !u.is_empty());
        if let (Some(caller), Some(owner)) = (caller, owner) {
            let caller_key = resolve_identity_key(
                &blocked.chat_id,
                Some(caller),
                None,
                self.user_profile_store
                    .as_deref()
                    .map(|store| store as &dyn IdentityLinkResolver),
                Some(&blocked.channel_type),
            )?;
            if owner != caller && owner != caller_key {
                return Ok(Resubmission::Error {
                    reason: "user_mismatch".to_owned(),
                });
            }
        }
        let prompt = JsString::from_units(sb_js::trim_units(blocked.prompt.units()).to_vec());
        if prompt.is_empty() {
            return Ok(Resubmission::Error {
                reason: "blocked task has no prompt to resubmit".to_owned(),
            });
        }
        if let Some(manager) = &task_manager {
            manager.fail(task_id.to_owned(), SUPERSEDED_BY_RETRY.to_owned())?;
        }
        let message = IncomingMessage {
            channel_type: ChannelType::from(blocked.channel_type.as_str()),
            chat_id: blocked.chat_id.clone(),
            conversation_id: blocked.conversation_id.clone(),
            monitor_scope: None,
            user_id: owner.or(caller).unwrap_or_default().to_owned(),
            text: prompt,
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: date_now(),
        };
        let this = self.clone();
        let run = in_chat_lineage(task_id, move || this.handle_message(message));
        // `void`: a run that fails is an unhandled rejection.
        detach("resubmitBlockedTask", async move {
            run.await
                .map_err(|error| sb_rt::Thrown(error.message.to_string()))
        });
        Ok(Resubmission::Submitted)
    }

    /// Resumes a chat's checkpointed task as a new message.
    pub async fn continue_from_checkpoint(
        self: Rc<Self>,
        chat_id: String,
        task_id: Option<String>,
        user_id: Option<String>,
    ) -> ReplayStart {
        let store = self.checkpoint_store.borrow().clone();
        let Some(store) = store else {
            return refused("no_store");
        };
        if !self.resume_in_flight.borrow_mut().insert(chat_id.clone()) {
            return refused("resume_in_flight");
        }
        let in_flight = InFlight {
            orchestrator: self.clone(),
            chat_id: chat_id.clone(),
        };

        let loaded = match task_id.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => start(store.load_by_task_id(&JsString::from(id))).await,
            None => start(store.load_latest(&JsString::from(chat_id.as_str()), None)).await,
        };
        let cp = match loaded {
            Ok(Some(cp)) => cp,
            Ok(None) => return ReplayStart::NotFound { reason: None },
            Err(error) => return refused(error.message()),
        };
        if cp.text("chatId") != Some(&JsString::from(chat_id.as_str())) {
            return refused("chat_mismatch");
        }
        let user = user_id.as_deref().filter(|u| !u.is_empty());
        if let Some(user) = user
            && cp.user_id().is_some_and(|owner| {
                !owner.is_empty() && !owner.units().iter().copied().eq(user.encode_utf16())
            })
        {
            return refused("user_mismatch");
        }
        let text = cp.text("lastUserMessage").map_or_else(JsString::new, |t| {
            JsString::from_units(sb_js::trim_units(t.units()).to_vec())
        });
        if text.is_empty() {
            return refused("empty_last_user_message");
        }

        match self
            .dispatch_replay(store, cp, text, chat_id, user_id, in_flight)
            .await
        {
            Ok(carried) => ReplayStart::Resumed { carried },
            Err(error) => refused(&error.message()),
        }
    }

    /// The body of the original's last `try`.
    async fn dispatch_replay(
        self: &Rc<Self>,
        store: Rc<sb_records::checkpoint_store::TaskCheckpointStore>,
        cp: Checkpoint,
        text: JsString,
        chat_id: String,
        user_id: Option<String>,
        in_flight: InFlight,
    ) -> Result<sb_rt::Task<Result<bool, AppError>>, AgentError> {
        let session = self.session_manager.get_or_create_session(&chat_id)?;
        let live_budget = self.get_live_interactive_token_budget()?;
        // `Math.round`, which keeps the sign of a negative zero.
        let budget_k = sb_js::number::number_to_string((live_budget / 1000.0 + 0.5).floor());
        let mut meta = Meta::new();
        meta.insert("chatId", chat_id.as_str());
        meta.insert("liveBudget", live_budget);
        meta.insert("unlimited", live_budget == -1.0);
        meta.insert(
            "unifiedBudgetManagerSet",
            self.unified_budget_manager.borrow().is_some(),
        );
        sb_log::get_logger()?.debug(
            "continueFromCheckpoint: resuming with live token budget",
            Some(meta),
        )?;

        let abbrev = if text.len() > 80 {
            let mut cut = JsString::from_units(text.units()[..80].to_vec());
            cut.push_str("...");
            cut
        } else {
            text.clone()
        };
        let mut confirmation = JsString::from("▶️ **Resuming previous task from**: _");
        confirmation.push(&abbrev);
        confirmation.push_str("_\n▶️ **Önceki görevden devam**: _");
        confirmation.push(&abbrev);
        confirmation.push_str(&format!(
            "_\n\nNew budget: **{budget_k}K** tokens / Yeni bütçe: **{budget_k}K** token."
        ));
        let manager = self.session_manager.clone();
        let chat = chat_id.clone();
        start(async move {
            manager
                .send_visible_assistant_markdown(&chat, &session, &confirmation, None)
                .await
        })
        .await?;

        let last_seen = self.last_routing_by_chat.borrow().get(&chat_id).cloned();
        let cp_channel = cp.text("channelType").map(JsString::to_string_lossy);
        let conversation_id = if cp_channel.as_deref().is_some_and(|c| !c.is_empty()) {
            cp.text("conversationId").map(JsString::to_string_lossy)
        } else {
            last_seen.as_ref().and_then(|r| r.conversation_id.clone())
        };
        let channel_type = match (&cp_channel, &last_seen) {
            (Some(channel), _) => ChannelType::from(channel.as_str()),
            (None, Some(routing)) => routing.channel_type.clone(),
            (None, None) => ChannelType::Web,
        };
        let replay_user = cp
            .user_id()
            .map(JsString::to_string_lossy)
            .filter(|u| !u.is_empty())
            .or_else(|| user_id.filter(|u| !u.is_empty()))
            .or_else(|| last_seen.map(|r| r.user_id).filter(|u| !u.is_empty()))
            .unwrap_or_else(|| chat_id.clone());
        let message = IncomingMessage {
            channel_type,
            chat_id: chat_id.clone(),
            conversation_id,
            monitor_scope: None,
            user_id: replay_user,
            text,
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: date_now(),
        };

        let task_id = cp.task_id().cloned().unwrap_or_default();
        if let Err(error) = start(store.clear(&task_id)).await {
            sb_log::get_logger()?.warn(
                "Failed to clear checkpoint after resume trigger",
                Some(error_meta(None, &task_id, error.message())),
            )?;
        }

        let dispatched_at = date_now();
        let this = self.clone();
        let lineage = task_id.to_string_lossy();
        let observed = start(observe_replay(move || {
            let run = in_chat_lineage(&lineage, move || this.handle_message(message));
            async move { run.await }
        }));
        let this = self.clone();
        Ok(start(async move {
            // `.catch`, `.then(async)`, `.finally`: the turns of the queue each takes.
            let replayed = observed.await;
            let completed = match replayed {
                Ok(completed) => completed,
                Err(error) => {
                    sb_log::get_logger()
                        .map_err(|e| AppError::new(e.to_string()))?
                        .error(
                            "continueFromCheckpoint: handleMessage failed",
                            Some(error_meta(Some(&chat_id), &task_id, &error.message)),
                        )
                        .map_err(|e| AppError::new(e.message))?;
                    false
                }
            };
            yield_now().await;
            if !completed {
                let store: Rc<dyn CheckpointStore> = store;
                let keeper = this.clone();
                let restored = start(restore_failed_replay(
                    store,
                    move |kept| -> LocalFuture<'static, Result<(), AppError>> {
                        let saved = start(keeper.persist_checkpoint(kept));
                        Box::pin(async move { saved.await })
                    },
                    cp,
                    dispatched_at,
                ))
                .await;
                if let Err(error) = restored {
                    sb_log::get_logger()
                        .map_err(|e| AppError::new(e.to_string()))?
                        .warn(
                            "continueFromCheckpoint: failed to restore checkpoint after the replay failed",
                            Some(error_meta(None, &task_id, &error.message)),
                        )
                        .map_err(|e| AppError::new(e.message))?;
                }
                yield_now().await;
            }
            yield_now().await;
            drop(in_flight);
            yield_now().await;
            Ok(completed)
        }))
    }

    /// Writes a checkpoint where a store is wired; a failed write is logged.
    pub(crate) async fn persist_checkpoint(
        self: Rc<Self>,
        checkpoint: Checkpoint,
    ) -> Result<(), AppError> {
        let store = self.checkpoint_store.borrow().clone();
        let Some(store) = store else {
            return Ok(());
        };
        if let Err(error) = start(store.save(&checkpoint)).await {
            let mut meta = Meta::new();
            meta.insert("error", format!("{}: {}", error.name(), error.message()));
            meta.insert("taskId", checkpoint.task_id().cloned().unwrap_or_default());
            sb_log::get_logger()
                .map_err(|e| AppError::new(e.to_string()))?
                .warn("Task checkpoint save failed", Some(meta))
                .map_err(|e| AppError::new(e.message))?;
        }
        Ok(())
    }

    pub(crate) async fn save_budget_exceeded_checkpoint(
        self: Rc<Self>,
        params: CheckpointParams,
        used: f64,
        budget: f64,
    ) -> Result<(), AppError> {
        let mut object = checkpoint(&params, CheckpointStage::BudgetExceeded);
        if budget.is_finite() {
            let mut state = Object::new();
            state.insert("used", used);
            state.insert("budget", budget);
            object.insert("budgetState", Value::Object(state));
        }
        start(self.persist_checkpoint(Checkpoint::from_object(object))).await
    }

    pub(crate) async fn save_rolling_checkpoint(
        self: Rc<Self>,
        params: CheckpointParams,
    ) -> Result<(), AppError> {
        let object = checkpoint(&params, CheckpointStage::ProviderFailed);
        start(self.persist_checkpoint(Checkpoint::from_object(object))).await
    }

    fn quota_stopped(&self) -> bool {
        let entries = self
            .provider_health
            .get_all_entries()
            .into_iter()
            .map(|(_, entry)| QuotaHealthView {
                status: entry.status(),
                last_error: entry.last_error(),
            });
        // No registry, no claim: an unknown cause is not a quota cause.
        is_quota_stop(entries).unwrap_or(false)
    }

    pub(crate) fn map_terminal_reason_to_message_key(
        &self,
        reason: Option<&str>,
        status: Option<TerminalStatus>,
    ) -> Option<MessageKey> {
        let status = status.map(|status| match status {
            TerminalStatus::Completed => RunStatus::Completed,
            TerminalStatus::Failed => RunStatus::Failed,
            TerminalStatus::Blocked => RunStatus::Blocked,
        });
        let mut stopped = || self.quota_stopped();
        terminal_message_key_of(reason, status, Some(&mut stopped))
    }
}
