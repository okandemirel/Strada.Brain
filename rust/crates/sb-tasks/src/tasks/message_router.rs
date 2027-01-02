//! `tasks/message-router.ts`: the central routing layer for inbound messages. A command goes to
//! the command handler; anything else becomes a task.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, send_channel_notice};
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::tasks::types::{ClassificationResult, get_task_conversation_key};
use sb_contracts::traits::{CampaignControl, CommandGate};
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_goals::tasks::message_bursting::{build_batched_prompt, build_burst_or_queue_notice};
use sb_js::JsString;
use sb_log::logger::{Meta, MetaValue};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::{Thrown, TimerHandle, date_now, detach, set_timeout, start, yield_now};
use sb_turn::agents::orchestrator_write_gate::{ChatWork, note_waiting_person};

use super::pending_question::{Continuation, ReplyFrom, continuation_for};
use super::task_manager::{SubmitOptions, TaskManager};
use crate::js::{Level, awaited, log, log_meta, trimmed};
use crate::{Error, error_text};

const QUEUE_NOTICE_COOLDOWN_MS: f64 = 15_000.0;
/// Upper bound on the tracked per-conversation queue-notice cooldowns.
const MAX_QUEUE_NOTICE_COOLDOWNS: usize = 500;

#[derive(Clone)]
pub struct MessageRouterOptions {
    pub burst_window_ms: f64,
    pub max_burst_messages: f64,
    /// Every channel message reaches the agent through this router, so it is counted here.
    pub metrics: Option<Rc<MetricsCollector>>,
}

struct PendingTaskBatch {
    /// The conversation this burst belongs to (what active-task checks compare against).
    conversation_key: String,
    chat_id: String,
    channel_type: String,
    messages: Vec<IncomingMessage>,
    timer: Option<TimerHandle>,
}

pub struct MessageRouter {
    task_manager: Rc<TaskManager>,
    command_handler: Rc<dyn CommandGate>,
    channel: Option<Rc<dyn IChannelSender>>,
    /// The source's `chatWorkStore()`, which `noteWaitingPerson` writes to.
    chat_work: ChatWork,
    notified_chats: RefCell<Option<HashSet<String>>>,
    startup_notice_markdown: RefCell<Option<String>>,
    /// By conversation and sender: one burst per sender.
    pending_task_batches: RefCell<LinkedHashMap<String, PendingTaskBatch>>,
    queue_notice_cooldowns: RefCell<LinkedHashMap<String, f64>>,
    options: MessageRouterOptions,
    startup_notice_timer: RefCell<Option<TimerHandle>>,
    campaign_manager: RefCell<Option<Rc<dyn CampaignControl>>>,
    /// What the timers and the detached flushes point back to.
    this: std::rc::Weak<MessageRouter>,
}

fn key_of(msg: &IncomingMessage) -> String {
    get_task_conversation_key(
        &msg.chat_id,
        msg.channel_type.as_str(),
        msg.conversation_id.as_deref(),
    )
}

fn texts(messages: &[IncomingMessage]) -> Vec<JsString> {
    messages.iter().map(|m| m.text.clone()).collect()
}

fn warn_chat(message: &str, chat_id: &str, error: &str) {
    log(
        Level::Warn,
        message,
        [("chatId", chat_id.into()), ("error", error.into())],
    );
}

impl MessageRouter {
    pub fn new(
        task_manager: Rc<TaskManager>,
        command_handler: Rc<dyn CommandGate>,
        channel: Option<Rc<dyn IChannelSender>>,
        startup_notices: &[String],
        options: MessageRouterOptions,
        chat_work: ChatWork,
    ) -> Rc<Self> {
        let mut notices: Vec<&str> = Vec::new();
        for notice in startup_notices.iter().map(|n| sb_js::trim(n)) {
            if !notice.is_empty() && !notices.contains(&notice) {
                notices.push(notice);
            }
        }
        let startup_notice = (!notices.is_empty()).then(|| {
            let mut lines = vec!["*System Status*".to_owned(), String::new()];
            lines.extend(notices.iter().map(|notice| format!("- {notice}")));
            lines.join("\n")
        });

        let router = Rc::new_cyclic(|this| MessageRouter {
            task_manager,
            command_handler,
            channel,
            chat_work,
            notified_chats: RefCell::new(Some(HashSet::new())),
            startup_notice_markdown: RefCell::new(startup_notice),
            pending_task_batches: RefCell::default(),
            queue_notice_cooldowns: RefCell::default(),
            options,
            startup_notice_timer: RefCell::default(),
            campaign_manager: RefCell::default(),
            this: this.clone(),
        });

        // The startup notice state is cleared after 60 s: no need to track chats forever.
        let this = router.this.clone();
        let timer = set_timeout(60_000.0, move || {
            if let Some(router) = this.upgrade() {
                *router.notified_chats.borrow_mut() = None;
                *router.startup_notice_markdown.borrow_mut() = None;
                *router.startup_notice_timer.borrow_mut() = None;
            }
        });
        timer.unref();
        *router.startup_notice_timer.borrow_mut() = Some(timer);
        router
    }

    /// Late-set: the campaign layer is constructed after the router's dependencies.
    pub fn set_campaign_manager(&self, manager: Rc<dyn CampaignControl>) {
        *self.campaign_manager.borrow_mut() = Some(manager);
    }

    /// What `set_campaign_manager` was given.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn campaign_manager_for_tests(&self) -> Option<Rc<dyn CampaignControl>> {
        self.campaign_manager.borrow().clone()
    }

    pub fn dispose(&self) {
        if let Some(timer) = self.startup_notice_timer.borrow_mut().take() {
            timer.clear();
        }
        // Buffered burst messages are DROPPED: nothing could deliver their results any more.
        let batches = std::mem::take(&mut *self.pending_task_batches.borrow_mut());
        for (_, batch) in &batches {
            if let Some(timer) = &batch.timer {
                timer.clear();
            }
        }
        self.queue_notice_cooldowns.borrow_mut().clear();
    }

    fn campaign(&self) -> Option<Rc<dyn CampaignControl>> {
        self.campaign_manager.borrow().clone()
    }

    async fn campaign_intake(
        campaign: Rc<dyn CampaignControl>,
        msg: IncomingMessage,
    ) -> Result<bool, AppError> {
        start(async move { campaign.try_handle_incoming(msg).await }).await
    }

    /// The part of routing every inbound path must run before doing its own thing: slash commands
    /// and campaign intake. True when the message was consumed.
    pub async fn pre_route(self: Rc<Self>, msg: IncomingMessage) -> Result<bool, AppError> {
        if trimmed(&msg.text).is_empty() {
            return Ok(false);
        }
        if let Some(campaign) = self.campaign() {
            campaign.follow_requester(msg.clone())?;
        }
        if is_command(&detect_command(&msg.text)) {
            start(self.route(msg)).await?;
            return Ok(true);
        }
        if let Some(campaign) = self.campaign() {
            match Self::campaign_intake(campaign, msg.clone()).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(error) => warn_chat(
                    "Campaign intake failed in preRoute; falling through",
                    &msg.chat_id,
                    &error.message,
                ),
            }
        }
        // The multi-agent handler runs only this front, so "devam et" is probed here too.
        // Returned, not awaited: this promise adopts the probe's, which takes a tick of its own.
        let probe = start(self.try_implicit_recovery(msg));
        yield_now().await;
        Ok(probe.await)
    }

    /// Route an incoming message. This bypasses the session lock for commands, so /status works
    /// during long tasks.
    pub async fn route(self: Rc<Self>, msg: IncomingMessage) -> Result<(), AppError> {
        if trimmed(&msg.text).is_empty() {
            return Ok(());
        }

        start(self.clone().send_startup_notice(msg.chat_id.clone())).await;
        if let Some(campaign) = self.campaign() {
            campaign.follow_requester(msg.clone())?;
        }

        let detection = detect_command(&msg.text);
        if is_command(&detection) {
            start(self.clone().flush_pending_chat(key_of(&msg))).await?;
            return self.run_command(msg, detection).await;
        }

        // Campaign layer: a campaign reply or a freshly shared GDD never becomes an ordinary
        // task.
        if let Some(campaign) = self.campaign() {
            let handled = match Self::campaign_intake(campaign, msg.clone()).await {
                Ok(true) => start(self.clone().flush_pending_chat(key_of(&msg)))
                    .await
                    .map(|()| true),
                other => other,
            };
            match handled {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                // Intake must never break normal routing.
                Err(error) => warn_chat(
                    "Campaign intake failed; falling back to task submission",
                    &msg.chat_id,
                    &error.message,
                ),
            }
        }

        // Implicit recovery ("continue", "retry") before the burst buffer; the flush comes only
        // once the probe has consumed the message.
        if start(self.clone().try_implicit_recovery(msg.clone())).await {
            return start(self.flush_pending_chat(key_of(&msg))).await;
        }

        self.buffer_task_submission(msg);
        Ok(())
    }

    async fn run_command(
        self: Rc<Self>,
        msg: IncomingMessage,
        detection: Detection,
    ) -> Result<(), AppError> {
        let (command, member, args) = match detection {
            Detection::Classified(ClassificationResult::Command(parsed)) => {
                (Some(parsed.command), None, parsed.args)
            }
            Detection::ObjectMember { member, args } => (None, Some(member), args),
            Detection::Classified(ClassificationResult::TaskRequest(_)) => return Ok(()),
        };
        let mut meta = Meta::new();
        meta.insert("chatId", msg.chat_id.as_str());
        if let Some(command) = command {
            meta.insert("command", command.as_str());
        }
        meta.insert(
            "args",
            MetaValue::from(sb_js::json::Value::Array(
                args.iter()
                    .cloned()
                    .map(sb_js::json::Value::String)
                    .collect(),
            )),
        );
        log_meta(Level::Debug, "Message classified as command", meta);

        let handler = self.command_handler.clone();
        let user_id = Some(msg.user_id);
        let channel_type = Some(msg.channel_type.as_str().to_owned());
        let chat_id = msg.chat_id;
        start(async move {
            match (command, member) {
                (Some(command), _) => {
                    handler
                        .handle(chat_id, command, args, user_id, channel_type)
                        .await
                }
                (None, Some(member)) => {
                    handler
                        .handle_object_member(chat_id, member, args, user_id, channel_type)
                        .await
                }
                (None, None) => Ok(()),
            }
        })
        .await
    }

    /// The implicit-recovery probe; true when it consumed the message.
    async fn try_implicit_recovery(self: Rc<Self>, msg: IncomingMessage) -> bool {
        // An attachment is content of its own: consuming the message would drop it.
        if msg.attachments.as_ref().is_some_and(|a| !a.is_empty()) {
            return false;
        }
        let handler = self.command_handler.clone();
        let chat_id = msg.chat_id.clone();
        let probe = start(async move {
            handler
                .try_handle_implicit_recovery(
                    msg.chat_id,
                    msg.text,
                    Some(msg.user_id),
                    Some(msg.channel_type.as_str().to_owned()),
                )
                .await
        });
        match probe.await {
            Ok(handled) => {
                if handled {
                    log(
                        Level::Info,
                        "Message classified as implicit recovery intent",
                        [("chatId", chat_id.as_str().into())],
                    );
                }
                handled
            }
            // Never let implicit recovery break normal routing.
            Err(error) => {
                warn_chat(
                    "Implicit recovery probe failed; falling back to task submission",
                    &chat_id,
                    &error.message,
                );
                false
            }
        }
    }

    async fn send_startup_notice(self: Rc<Self>, chat_id: String) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let Some(notice) = self.startup_notice_markdown.borrow().clone() else {
            return;
        };
        match self.notified_chats.borrow_mut().as_mut() {
            Some(chats) if !chats.contains(&chat_id) => chats.insert(chat_id.clone()),
            _ => return,
        };

        if let Err(error) =
            awaited(channel.send_markdown(&chat_id, &notice.as_str().into(), None)).await
        {
            warn_chat(
                "Failed to send startup capability notice",
                &chat_id,
                &error.message,
            );
        }
    }

    fn buffer_task_submission(&self, msg: IncomingMessage) {
        let conversation_key = key_of(&msg);
        // ONE BURST PER SENDER: two people typing in one room inside the window must not be
        // merged into one task attributed to whoever spoke last.
        let batch_key = format!("{conversation_key}\u{0}{}", msg.user_id);
        let full = {
            let mut batches = self.pending_task_batches.borrow_mut();
            if let Some(existing) = batches.get_mut(&batch_key) {
                existing.chat_id.clone_from(&msg.chat_id);
                existing.channel_type = msg.channel_type.as_str().to_owned();
                existing.messages.push(msg);
                existing.messages.len() as f64 >= self.options.max_burst_messages
            } else {
                batches.insert(
                    batch_key.clone(),
                    PendingTaskBatch {
                        conversation_key,
                        chat_id: msg.chat_id.clone(),
                        channel_type: msg.channel_type.as_str().to_owned(),
                        messages: vec![msg],
                        timer: None,
                    },
                );
                false
            }
        };
        if full {
            self.flush_later(batch_key);
            return;
        }
        self.schedule_flush(batch_key);
    }

    /// `void this.flushPendingChat(key)`.
    fn flush_later(&self, key: String) {
        if let Some(router) = self.this.upgrade() {
            detach("MessageRouter.flushPendingChat", async move {
                router
                    .flush_pending_chat(key)
                    .await
                    .map_err(|error| Thrown(error_text(&error)))
            });
        }
    }

    fn schedule_flush(&self, batch_key: String) {
        // The timer holds the router: a buffered message is submitted whoever let the router go.
        let router = self.this.upgrade();
        let mut batches = self.pending_task_batches.borrow_mut();
        let Some(batch) = batches.get_mut(&batch_key) else {
            return;
        };
        if let Some(timer) = batch.timer.take() {
            timer.clear();
        }
        batch.timer = Some(set_timeout(self.options.burst_window_ms, move || {
            if let Some(router) = router {
                router.flush_later(batch_key);
            }
        }));
    }

    /// Flushes one batch by its key, or, given a conversation key, every sender's batch in that
    /// conversation.
    fn flush_pending_chat(
        self: Rc<Self>,
        key: String,
    ) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        Box::pin(async move {
            if !self.pending_task_batches.borrow().contains_key(&key) {
                let prefix = format!("{key}\u{0}");
                let siblings: Vec<String> = self
                    .pending_task_batches
                    .borrow()
                    .keys()
                    .filter(|k| k.starts_with(&prefix))
                    .cloned()
                    .collect();
                for sibling in siblings {
                    start(self.clone().flush_pending_chat(sibling)).await?;
                }
                return Ok(());
            }
            let Some(batch) = self.pending_task_batches.borrow_mut().remove(&key) else {
                return Ok(());
            };
            if let Some(timer) = &batch.timer {
                timer.clear();
            }
            let queued = self.submit_batch(&batch)?;
            start(self.send_burst_or_queue_notice(batch, queued)).await;
            Ok(())
        })
    }

    /// Submits the batch as one task; true when the conversation already had one running.
    fn submit_batch(&self, batch: &PendingTaskBatch) -> Result<bool, AppError> {
        let messages = &batch.messages;
        let prompt = build_batched_prompt(&texts(messages));
        let attachments: Vec<_> = messages
            .iter()
            .flat_map(|m| m.attachments.iter().flatten().cloned())
            .collect();
        let user_id = messages
            .iter()
            .rev()
            .find(|m| !sb_js::trim(&m.user_id).is_empty())
            .map(|m| m.user_id.clone());
        let conversation_id = messages
            .iter()
            .rev()
            .filter_map(|m| m.conversation_id.as_ref())
            .find(|id| !sb_js::trim(id).is_empty())
            .cloned();

        // One message per submitted batch: a coalesced burst is one unit of work.
        if let Some(metrics) = &self.options.metrics {
            metrics.record_message();
        }

        log(
            Level::Info,
            "Message submitted as task",
            [
                ("chatId", batch.chat_id.as_str().into()),
                ("channelType", batch.channel_type.as_str().into()),
                ("promptLength", (prompt.len() as f64).into()),
                ("burstCount", (messages.len() as f64).into()),
            ],
        );

        let active = self.has_active_task_for_conversation(&batch.conversation_key, &batch.chat_id);
        let active = active.map_err(Error::into_app)?;
        let answered = self.answered_question(
            ReplyFrom {
                channel_type: &batch.channel_type,
                chat_id: &batch.chat_id,
                user_id: user_id.as_deref(),
                conversation_id: conversation_id.as_deref(),
            },
            &prompt,
        );
        let (prompt, parent_id) = match answered {
            Some(answer) => (answer.prompt, Some(answer.parent_id)),
            None => (prompt, None),
        };
        let task = self
            .task_manager
            .submit(
                &batch.chat_id,
                &batch.channel_type,
                &prompt,
                SubmitOptions {
                    attachments: (!attachments.is_empty()).then_some(attachments),
                    conversation_id,
                    user_id: user_id.clone(),
                    parent_id,
                    ..SubmitOptions::default()
                },
            )
            .map_err(Error::into_app)?;
        note_waiting_person(
            &self.chat_work,
            &task.id,
            task.origin.map(|o| o.as_str()),
            task.campaign_id.as_deref(),
            user_id.as_deref(),
        )?;
        Ok(active)
    }

    /// A message that answers a waiting task continues it; a failed lookup never holds a message
    /// back.
    fn answered_question(&self, from: ReplyFrom<'_>, reply: &JsString) -> Option<Continuation> {
        continuation_for(&self.task_manager, from, reply).unwrap_or_else(|error| {
            log(
                Level::Warn,
                "Could not look for a waiting question; submitting the message as a new task",
                [("error", error.text().into())],
            );
            None
        })
    }

    fn has_active_task_for_conversation(
        &self,
        conversation_key: &str,
        chat_id: &str,
    ) -> Result<bool, Error> {
        Ok(self
            .task_manager
            .list_active_tasks(chat_id)?
            .iter()
            .any(|task| {
                get_task_conversation_key(
                    &task.chat_id,
                    &task.channel_type,
                    task.conversation_id.as_deref(),
                ) == conversation_key
            }))
    }

    async fn send_burst_or_queue_notice(
        self: Rc<Self>,
        batch: PendingTaskBatch,
        queued_behind_active_task: bool,
    ) {
        let Some(channel) = self.channel.clone() else {
            return;
        };

        if queued_behind_active_task {
            let now = date_now();
            let until = self
                .queue_notice_cooldowns
                .borrow()
                .get(&batch.conversation_key)
                .copied()
                .unwrap_or(0.0);
            if now < until {
                return;
            }
            self.prune_queue_notice_cooldowns(now);
            self.queue_notice_cooldowns.borrow_mut().replace(
                batch.conversation_key.clone(),
                now + QUEUE_NOTICE_COOLDOWN_MS,
            );
        }

        let Some(notice) =
            build_burst_or_queue_notice(&texts(&batch.messages), queued_behind_active_task)
        else {
            return;
        };

        // Queue and burst notices are status, not an answer.
        if let Err(error) = awaited(send_channel_notice(&*channel, &batch.chat_id, &notice)).await {
            warn_chat(
                "Failed to send queue/burst notice",
                &batch.chat_id,
                &error.message,
            );
        }
    }

    /// Drops expired cooldowns, then the oldest while the map is at the cap.
    fn prune_queue_notice_cooldowns(&self, now: f64) {
        let mut cooldowns = self.queue_notice_cooldowns.borrow_mut();
        cooldowns.retain(|_, until| *until > now);
        while cooldowns.len() >= MAX_QUEUE_NOTICE_COOLDOWNS {
            if cooldowns.pop_front().is_none() {
                break;
            }
        }
    }
}

/// `classification.type === "command"`.
fn is_command(detection: &Detection) -> bool {
    !matches!(
        detection,
        Detection::Classified(ClassificationResult::TaskRequest(_))
    )
}

#[cfg(test)]
#[path = "message_router_bounds_test.rs"]
mod bounds_test;
