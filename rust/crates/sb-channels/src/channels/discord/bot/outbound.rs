//! The outbound queue and what goes through it: text, markdown, typing and threads.

use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::ErrorClass;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, SendMarkdownOptions};
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_js::JsString;
use sb_log::Level;
use sb_rt::{set_interval, start, yield_now};

use super::super::formatters::format_to_discord_markdown;
use super::super::rate_limiter::DiscordRateLimiter;
use super::client::{Outgoing, TextChannel};
use super::{DiscordChannel, Inner, log};
use crate::channels::chunk_text::chunk_text;
use crate::channels::message_queue::{
    MessageQueue, MessageQueueOptions, QueueOrdering, math_random,
};

const MAX_RETRIES: f64 = 3.0;
const RETRY_BASE_DELAY_MS: f64 = 1000.0;
const QUEUE_PROCESS_INTERVAL_MS: f64 = 100.0;
const RATE_LIMIT_BACKOFF_MS: f64 = 5000.0;
const MESSAGE_TIMEOUT_MS: f64 = 30_000.0;
/// Discord's limit for one message.
pub(super) const DISCORD_MAX_MESSAGE_LENGTH: f64 = 2000.0;

/// A queued payload.
#[derive(Clone)]
pub(super) struct Queued {
    /// Drawn for every entry, and read by nothing.
    #[allow(dead_code)]
    pub id: String,
    pub chat_id: String,
    pub kind: Kind,
}

#[derive(Clone)]
pub(super) enum Kind {
    Text(JsString),
    Markdown {
        content: JsString,
        /// A run's final response: recorded under each sent message id.
        attribution: Option<ResponseAttribution>,
    },
    Thread {
        name: JsString,
        auto_archive_duration: Option<f64>,
    },
    Confirmation {
        request: Rc<ConfirmationRequest>,
        confirm_id: String,
    },
}

/// What a queued send settles with: the thread's id for a thread.
pub(super) type Queue = MessageQueue<Queued, Option<String>>;

/// `status === 429`.
fn is_rate_limit_error(error: &AppError) -> bool {
    match error.class {
        Some(ErrorClass::HttpStatus { status, .. } | ErrorClass::ApiStatus(status)) => {
            status == 429.0
        }
        _ => false,
    }
}

fn extract_retry_after(error: &AppError) -> Option<f64> {
    match error.class {
        Some(ErrorClass::HttpStatus { retry_after_ms, .. }) => retry_after_ms,
        _ => None,
    }
}

pub(super) fn queue(channel: Weak<Inner>, rate_limiter: DiscordRateLimiter) -> Queue {
    let connected = channel.clone();
    MessageQueue::new(MessageQueueOptions {
        max_retries: MAX_RETRIES,
        base_delay_ms: RETRY_BASE_DELAY_MS,
        max_delay_ms: None,
        batch_size: 5.0,
        timeout_ms: Some(MESSAGE_TIMEOUT_MS),
        ordering: QueueOrdering::Fifo,
        jitter: false,
        skip_backed_off: false,
        rate_limit_backoff_ms: RATE_LIMIT_BACKOFF_MS,
        process_item: Rc::new(move |item: Queued| {
            let channel = channel.upgrade();
            let rate_limiter = rate_limiter.clone();
            Box::pin(async move {
                let Some(inner) = channel else {
                    return Ok(None);
                };
                let sent = start(DiscordChannel(inner).process_queued_message(item)).await;
                if let Err(error) = &sent
                    && is_rate_limit_error(error)
                {
                    let retry_after = extract_retry_after(error).unwrap_or(RATE_LIMIT_BACKOFF_MS);
                    rate_limiter.report_rate_limit_error(Some(retry_after))?;
                    log(
                        Level::Warn,
                        "Discord rate limited",
                        [("retryAfter", retry_after.into())],
                    )?;
                }
                sent
            })
        }),
        is_rate_limit_error: Rc::new(is_rate_limit_error),
        extract_retry_after: Rc::new(extract_retry_after),
        is_connected: Some(Rc::new(move || {
            connected
                .upgrade()
                .is_some_and(|inner| inner.state.borrow().is_connected)
        })),
        random: Rc::new(math_random),
    })
}

pub(super) fn invalid_channel(chat_id: &str) -> AppError {
    AppError::new(format!("Invalid channel: {chat_id}"))
}

pub(super) fn chunks(text: &JsString) -> Result<Vec<JsString>, AppError> {
    chunk_text(text, DISCORD_MAX_MESSAGE_LENGTH).map_err(|e| AppError::new(e.to_string()))
}

impl DiscordChannel {
    pub(super) fn start_queue_processor(&self) {
        let queue = self.0.queue.clone();
        let timer = set_interval(QUEUE_PROCESS_INTERVAL_MS, move || {
            let _ = start(queue.process_queue());
        });
        self.0.state.borrow_mut().queue_interval = Some(timer);
    }

    /// `enqueueMessage`: the promise of the send.
    pub(super) fn enqueue(
        &self,
        chat_id: &str,
        kind: Kind,
    ) -> sb_rt::Task<Result<Option<String>, AppError>> {
        let item = Queued {
            id: (self.0.random_uuid)(),
            chat_id: chat_id.to_owned(),
            kind,
        };
        self.0.queue.enqueue(item, 0.0)
    }

    async fn process_queued_message(self, item: Queued) -> Result<Option<String>, AppError> {
        let chat_id = item.chat_id;
        match item.kind {
            Kind::Text(content) => {
                start(self.clone().send_text_immediate(chat_id, content)).await?;
                Ok(None)
            }
            Kind::Markdown {
                content,
                attribution,
            } => {
                start(
                    self.clone()
                        .send_markdown_immediate(chat_id, content, attribution),
                )
                .await?;
                Ok(None)
            }
            Kind::Thread {
                name,
                auto_archive_duration,
            } => {
                let created = start(self.clone().create_thread_immediate(
                    chat_id,
                    name,
                    auto_archive_duration,
                ))
                .await?;
                Ok(Some(created))
            }
            // Only the send goes through the queue: the wait for a click is the caller's.
            Kind::Confirmation {
                request,
                confirm_id,
            } => {
                start(self.clone().send_confirmation_prompt(request, confirm_id)).await?;
                Ok(None)
            }
        }
    }

    pub(super) async fn queue_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.enqueue(chat_id, Kind::Text(text.clone())).await?;
        Ok(())
    }

    pub(super) async fn queue_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let kind = Kind::Markdown {
            content: markdown.clone(),
            attribution: options.and_then(|o| o.response_attribution),
        };
        self.enqueue(chat_id, kind).await?;
        Ok(())
    }

    async fn send_text_immediate(self, chat_id: String, text: JsString) -> Result<(), AppError> {
        let mut chunks = chunks(&text)?;
        if chunks.is_empty() {
            return Ok(());
        }
        // A waiting slash command takes the first chunk, the channel the rest.
        if let Some(reply) = self.take_reply_callback(&chat_id) {
            let first = chunks.remove(0);
            reply(first).await?;
        }
        start(self.clone().send_chunks_to_channel(chat_id, chunks)).await?;
        Ok(())
    }

    /// Sends each chunk through the rate limiter, and gives the message ids.
    pub(super) async fn send_chunks_to_channel(
        self,
        chat_id: String,
        chunks: Vec<JsString>,
    ) -> Result<Vec<String>, AppError> {
        let mut resolved: Option<Rc<dyn TextChannel>> = None;
        let mut sent_ids = Vec::new();
        for chunk in chunks {
            if chunk.is_empty() {
                continue;
            }
            start(self.0.rate_limiter.acquire()).await;
            let channel = match &resolved {
                Some(channel) => channel.clone(),
                None => {
                    let channel = self.fetch(&chat_id).await?;
                    let Some(channel) = channel.filter(|c| c.is_text_based()) else {
                        return Err(invalid_channel(&chat_id));
                    };
                    resolved = Some(channel.clone());
                    channel
                }
            };
            let sent = start(async move { channel.send(Outgoing::Content(chunk)).await }).await?;
            if let Some(id) = sent.id() {
                sent_ids.push(id);
            }
        }
        Ok(sent_ids)
    }

    /// `await this.client.channels.fetch(id)`.
    pub(super) async fn fetch(&self, id: &str) -> Result<Option<Rc<dyn TextChannel>>, AppError> {
        let (client, id) = (self.0.client.clone(), id.to_owned());
        start(async move { client.fetch_channel(&id).await }).await
    }

    async fn send_markdown_immediate(
        self,
        chat_id: String,
        markdown: JsString,
        attribution: Option<ResponseAttribution>,
    ) -> Result<(), AppError> {
        let formatted = format_to_discord_markdown(&markdown);
        let mut chunks = chunks(&formatted)?;
        if chunks.is_empty() {
            return Ok(());
        }
        if let Some(reply) = self.take_reply_callback(&chat_id) {
            let first = chunks.remove(0);
            reply(first).await?;
        }
        let ids = start(self.clone().send_chunks_to_channel(chat_id.clone(), chunks)).await?;
        self.record_response(&chat_id, ids, attribution);
        Ok(())
    }

    /// A final response is recorded under every message it was sent as.
    fn record_response(
        &self,
        chat_id: &str,
        ids: Vec<String>,
        attribution: Option<ResponseAttribution>,
    ) {
        let port = self.0.state.borrow().feedback_port.clone();
        let (Some(attribution), Some(port)) = (attribution, port) else {
            return;
        };
        for id in ids {
            port.record_response(chat_id, &id, attribution.clone());
        }
    }

    /// The typing indicator does not go through the queue.
    pub async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError> {
        let channel = self.fetch(chat_id).await?;
        if let Some(channel) = channel.filter(|c| c.is_text_based() && c.has_send_typing()) {
            start(async move { channel.send_typing().await }).await?;
        }
        Ok(())
    }

    /// `createThread`, giving the thread's id.
    pub async fn create_thread(
        &self,
        channel_id: &str,
        name: &JsString,
        auto_archive_duration: Option<f64>,
    ) -> Result<String, AppError> {
        let kind = Kind::Thread {
            name: name.clone(),
            auto_archive_duration,
        };
        let queued = self.enqueue(channel_id, kind);
        // The queue's promise is returned, not awaited: it is looked at a tick after the call.
        yield_now().await;
        let created = queued.await?;
        // Only a thread's send settles with an id.
        Ok(created.unwrap_or_default())
    }

    async fn create_thread_immediate(
        self,
        channel_id: String,
        name: JsString,
        auto_archive_duration: Option<f64>,
    ) -> Result<String, AppError> {
        start(self.0.rate_limiter.acquire()).await;
        let channel = self.fetch(&channel_id).await?;
        let Some(channel) = channel.filter(|c| c.is_text_based()) else {
            return Err(invalid_channel(&channel_id));
        };
        if !channel.has_threads() {
            return Err(AppError::new("Channel does not support threads"));
        }
        let name = name.substring(0, Some(100));
        let duration = auto_archive_duration.unwrap_or(1440.0);
        start(async move { channel.create_thread(name, duration).await }).await
    }

    /// `sendInThread`: chunks sent into an existing thread, past the queue.
    pub async fn send_in_thread(
        &self,
        thread_id: &str,
        content: &JsString,
        markdown: bool,
    ) -> Result<(), AppError> {
        let text = if markdown {
            format_to_discord_markdown(content)
        } else {
            content.clone()
        };
        let chunks = chunks(&text)?;
        if chunks.is_empty() {
            return Ok(());
        }
        start(self.0.rate_limiter.acquire()).await;
        let thread = self.fetch(thread_id).await?;
        let Some(thread) = thread.filter(|t| t.is_thread()) else {
            return Err(AppError::new(format!("Invalid thread: {thread_id}")));
        };
        for (i, chunk) in chunks.into_iter().enumerate() {
            if i > 0 {
                start(self.0.rate_limiter.acquire()).await;
            }
            let thread = thread.clone();
            start(async move { thread.send(Outgoing::Content(chunk)).await }).await?;
        }
        Ok(())
    }
}
