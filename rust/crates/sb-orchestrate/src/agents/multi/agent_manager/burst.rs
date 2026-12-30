//! Burst batching of background messages, and the queue notices.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::tasks::types::get_task_conversation_key;
use sb_goals::tasks::message_bursting::{build_batched_prompt, build_burst_or_queue_notice};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::{RegExp, replace};
use sb_log::logger::{Meta, get_logger, get_logger_safe};
use sb_rt::{Thrown, TimerHandle, date_now, detach, set_timeout, start};

use super::lifecycle::{AgentManager, LiveAgent};

pub(super) const QUEUE_NOTICE_COOLDOWN_MS: f64 = 15_000.0;

pub(super) struct PendingBackgroundBatch {
    pub live: Rc<LiveAgent>,
    pub messages: Vec<IncomingMessage>,
    pub timer: Option<TimerHandle>,
}

/// `text.replace(/\s+/g, " ").slice(0, 120)`.
fn sample(text: &JsString) -> JsString {
    let pattern: Vec<u16> = r"\s+".encode_utf16().collect();
    let collapsed = match RegExp::new(&pattern, "g") {
        Ok(mut re) => JsString::from_units(replace(text.units(), &mut re, &[u16::from(b' ')])),
        // The pattern is a constant that compiles.
        Err(_) => text.clone(),
    };
    collapsed.slice(0, Some(120))
}

/// What `stopAgent` tells the chat of the first dropped message.
pub(super) fn stopped_notice(batch: &PendingBackgroundBatch) -> Option<(String, JsString)> {
    let first = batch.messages.first()?;
    let count = batch.messages.len();
    let mut units: Vec<u16> = format!(
        "Agent stopped: {count} message{} you sent {} not started. Resend after restarting the agent:\n",
        if count == 1 { "" } else { "s" },
        if count == 1 { "was" } else { "were" },
    )
    .encode_utf16()
    .collect();
    for (at, message) in batch.messages.iter().enumerate() {
        if at > 0 {
            units.push(u16::from(b'\n'));
        }
        units.extend("- ".encode_utf16());
        units.extend_from_slice(sample(&message.text).units());
    }
    Some((first.chat_id.clone(), JsString::from_units(units)))
}

impl AgentManager {
    /// Names every buffered message a teardown drops.
    pub(super) fn report_dropped_burst(
        &self,
        site: &str,
        batches: &[Rc<RefCell<PendingBackgroundBatch>>],
    ) {
        let messages: Vec<IncomingMessage> = batches
            .iter()
            .flat_map(|b| b.borrow().messages.clone())
            .collect();
        if messages.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        let chat_ids: Vec<Value> = messages
            .iter()
            .filter(|m| seen.insert(m.chat_id.clone()))
            .map(|m| Value::from(m.chat_id.as_str()))
            .collect();
        let samples: Vec<Value> = messages
            .iter()
            .take(5)
            .map(|m| Value::String(sample(&m.text)))
            .collect();
        let mut meta = Meta::new();
        meta.insert("site", site);
        meta.insert("messages", messages.len() as f64);
        meta.insert("chatIds", Value::Array(chat_ids));
        meta.insert("sample", Value::Array(samples));
        let _ = get_logger_safe().warn(
            "Buffered burst messages dropped without being submitted",
            Some(meta),
        );
    }

    pub(super) fn buffer_background_message(
        self: &Rc<Self>,
        msg: IncomingMessage,
        live: Rc<LiveAgent>,
    ) {
        let key = live.instance.borrow().key.clone();
        let existing = self.pending_background_batches.borrow().get(&key).cloned();
        if let Some(existing) = existing {
            let full = {
                let mut batch = existing.borrow_mut();
                batch.live = live;
                batch.messages.push(msg);
                batch.messages.len() as f64 >= self.max_burst_messages
            };
            if full {
                self.detach_flush(key);
                return;
            }
            self.schedule_background_batch_flush(key, &existing);
            return;
        }

        let batch = Rc::new(RefCell::new(PendingBackgroundBatch {
            live,
            messages: vec![msg],
            timer: None,
        }));
        self.pending_background_batches
            .borrow_mut()
            .replace(key.clone(), batch.clone());
        self.schedule_background_batch_flush(key, &batch);
    }

    fn schedule_background_batch_flush(
        self: &Rc<Self>,
        key: String,
        batch: &Rc<RefCell<PendingBackgroundBatch>>,
    ) {
        let armed = batch.borrow_mut().timer.take();
        if let Some(armed) = armed {
            armed.clear();
        }
        let weak = Rc::downgrade(self);
        let timer = set_timeout(self.message_burst_window_ms, move || {
            if let Some(manager) = weak.upgrade() {
                manager.detach_flush(key);
            }
        });
        batch.borrow_mut().timer = Some(timer);
    }

    /// `void this.flushBackgroundBatch(key)`.
    fn detach_flush(self: &Rc<Self>, key: String) {
        let this = self.clone();
        detach("AgentManager.flushBackgroundBatch", async move {
            this.flush_background_batch(key)
                .await
                .map_err(|e| Thrown(e.message))
        });
    }

    async fn flush_background_batch(self: Rc<Self>, key: String) -> Result<(), AppError> {
        let batch = self.pending_background_batches.borrow().get(&key).cloned();
        let submitter = self.background_task_submitter.borrow().clone();
        let (Some(batch), Some(submitter)) = (batch, submitter) else {
            return Ok(());
        };

        self.pending_background_batches.borrow_mut().remove(&key);
        let (messages, live, timer) = {
            let mut batch = batch.borrow_mut();
            (
                batch.messages.clone(),
                batch.live.clone(),
                batch.timer.take(),
            )
        };
        if let Some(timer) = timer {
            timer.clear();
        }

        let Some(latest) = messages.last().cloned() else {
            return Ok(());
        };

        let attachments: Vec<_> = messages
            .iter()
            .flat_map(|m| m.attachments.clone().unwrap_or_default())
            .collect();
        let conversation_key = get_task_conversation_key(
            &latest.chat_id,
            latest.channel_type.as_str(),
            latest.conversation_id.as_deref(),
        );
        let queued = self.has_active_task_for_conversation(&latest)?;
        let chat_id = latest.chat_id.clone();
        let merged = IncomingMessage {
            attachments: (!attachments.is_empty()).then_some(attachments),
            text: Self::build_batched_prompt_of(&messages),
            ..latest
        };

        if let Ok(logger) = get_logger() {
            let mut meta = Meta::new();
            meta.insert("key", key.as_str());
            meta.insert("burstCount", messages.len() as f64);
            meta.insert("promptLength", merged.text.units().len() as f64);
            let _ = logger.info("AgentManager submitted batched background work", Some(meta));
        }

        let submitted = submitter(merged, live.instance(), live.orchestrator.clone());
        start(submitted).await?;
        start(
            self.clone()
                .send_burst_or_queue_notice(messages, queued, conversation_key, chat_id),
        )
        .await?;
        self.sync_memory_count(&live)
    }

    fn build_batched_prompt_of(messages: &[IncomingMessage]) -> JsString {
        let texts: Vec<JsString> = messages.iter().map(|m| m.text.clone()).collect();
        build_batched_prompt(&texts)
    }

    pub(super) fn has_active_task_for_conversation(
        &self,
        msg: &IncomingMessage,
    ) -> Result<bool, AppError> {
        let Some(task_manager) = self.task_manager.borrow().clone() else {
            return Ok(false);
        };
        let key = get_task_conversation_key(
            &msg.chat_id,
            msg.channel_type.as_str(),
            msg.conversation_id.as_deref(),
        );
        Ok(task_manager
            .list_active_tasks(&msg.chat_id)?
            .iter()
            .any(|task| {
                get_task_conversation_key(
                    &task.chat_id,
                    &task.channel_type,
                    task.conversation_id.as_deref(),
                ) == key
            }))
    }

    pub(super) async fn send_burst_or_queue_notice(
        self: Rc<Self>,
        messages: Vec<IncomingMessage>,
        queued_behind_active_task: bool,
        conversation_key: String,
        chat_id: String,
    ) -> Result<(), AppError> {
        let texts: Vec<JsString> = messages.iter().map(|m| m.text.clone()).collect();
        let Some(notice) = build_burst_or_queue_notice(&texts, queued_behind_active_task) else {
            return Ok(());
        };

        if queued_behind_active_task {
            let until = self
                .queue_notice_cooldowns
                .borrow()
                .get(&conversation_key)
                .copied()
                .unwrap_or(0.0);
            if date_now() < until {
                return Ok(());
            }
            self.queue_notice_cooldowns
                .borrow_mut()
                .replace(conversation_key, date_now() + QUEUE_NOTICE_COOLDOWN_MS);
        }

        let channel = self.opts.channel.clone();
        let chat = chat_id.clone();
        let sent = start(async move { channel.send_text(&chat, &notice).await });
        if let Err(error) = sent.await {
            let mut meta = Meta::new();
            meta.insert("chatId", chat_id.as_str());
            meta.insert("error", error.message);
            get_logger()
                .map_err(|e| AppError::new(e.to_string()))?
                .warn("Failed to send multi-agent queue/burst notice", Some(meta))
                .map_err(|e| AppError::new(e.to_string()))?;
        }
        Ok(())
    }
}
