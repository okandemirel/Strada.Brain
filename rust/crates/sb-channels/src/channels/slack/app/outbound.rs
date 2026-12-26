//! The message queue's sends, and the calls that upload a file or open a modal.

use std::rc::{Rc, Weak};

use sb_contracts::channels::channel_core_interface::SendMarkdownOptions;
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Level, Meta};
use sb_rt::{Task, sleep, start};

use super::chat_id::parse_slack_chat_id;
use super::lifecycle::{Inner, SlackChannel, log, not_initialized};
use crate::channels::chunk_text::chunk_text;
use crate::channels::message_queue::{MessageQueue, MessageQueueOptions, QueueOrdering, Settled};
use crate::channels::slack::blocks::object;
use crate::channels::slack::bolt::{SlackError, Upload, member};
use crate::channels::slack::formatters::format_to_slack_mrkdwn;
use crate::channels::slack::returned;

const MAX_RETRIES: f64 = 3.0;
const RETRY_BASE_DELAY_MS: f64 = 1000.0;
const MAX_RETRY_DELAY_MS: f64 = 30000.0;
const RATE_LIMIT_BACKOFF_MS: f64 = 5000.0;
const MESSAGE_BATCH_SIZE: f64 = 5.0;
/// Under `chat.postMessage`'s limit, so that a long text is split, not cut.
const MAX_SLACK_TEXT_CHUNK: f64 = 39000.0;

/// `QueuedMessage`, without the cases nothing enqueues.
#[derive(Clone, Debug)]
pub struct QueuedMessage {
    pub id: String,
    pub channel_id: String,
    pub thread_ts: Option<String>,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub enum Body {
    Text(JsString),
    Markdown {
        content: JsString,
        /// A run's final response: recorded under each posted message's ts.
        attribution: Option<ResponseAttribution>,
    },
    File(FileData),
}

#[derive(Clone, Debug)]
pub struct FileData {
    pub file: Rc<[u8]>,
    pub filename: JsString,
    pub initial_comment: Option<JsString>,
    pub title: Option<JsString>,
}

/// The options of `uploadFile`.
#[derive(Clone, Debug, Default)]
pub struct UploadOptions {
    pub thread_ts: Option<String>,
    pub initial_comment: Option<JsString>,
    pub title: Option<JsString>,
}

/// `isRateLimitError`.
fn is_rate_limit(error: &SlackError) -> bool {
    error.code.as_deref() == Some("slack_sdk_rate_limit_error") || error.status_code == Some(429.0)
}

/// `extractRetryAfter`, in milliseconds.
fn retry_after_ms(error: &SlackError) -> Option<f64> {
    error.retry_after.map(|seconds| seconds * 1000.0)
}

/// A string, or `undefined`.
pub(super) fn optional(text: Option<&str>) -> Value {
    text.map_or(Value::Undefined, Value::from)
}

fn post(channel_id: &str, thread_ts: Option<&str>, text: JsString) -> [(&'static str, Value); 3] {
    [
        ("channel", channel_id.into()),
        ("thread_ts", optional(thread_ts)),
        ("text", text.into()),
    ]
}

impl SlackChannel {
    /// The shared queue: priority order, backed-off entries passed over, jittered retries.
    pub(super) fn make_queue(
        channel: Weak<Inner>,
        random: Rc<dyn Fn() -> f64>,
    ) -> MessageQueue<QueuedMessage, ()> {
        let process = channel.clone();
        let rate = channel.clone();
        let after = channel;
        MessageQueue::new(MessageQueueOptions {
            max_retries: MAX_RETRIES,
            base_delay_ms: RETRY_BASE_DELAY_MS,
            max_delay_ms: Some(MAX_RETRY_DELAY_MS),
            batch_size: MESSAGE_BATCH_SIZE,
            timeout_ms: None,
            ordering: QueueOrdering::Priority,
            jitter: true,
            skip_backed_off: true,
            rate_limit_backoff_ms: RATE_LIMIT_BACKOFF_MS,
            process_item: Rc::new(move |msg| -> LocalFuture<'static, Settled<()>> {
                let channel = process.upgrade().map(SlackChannel);
                Box::pin(async move {
                    let Some(channel) = channel else {
                        return Err(not_initialized());
                    };
                    channel.0.last_send_error.borrow_mut().take();
                    let done = start(channel.clone().process_queued(msg)).await;
                    done.map_err(|error| {
                        if is_rate_limit(&error) {
                            let wait = retry_after_ms(&error).unwrap_or(RATE_LIMIT_BACKOFF_MS);
                            let meta: Meta =
                                [("retryAfter", Value::from(wait))].into_iter().collect();
                            log(Level::Warn, "Slack rate limited", meta);
                        }
                        *channel.0.last_send_error.borrow_mut() = Some(error.clone());
                        AppError::from(error)
                    })
                })
            }),
            is_rate_limit_error: Rc::new(move |_| {
                rate.upgrade().is_some_and(|inner| {
                    inner
                        .last_send_error
                        .borrow()
                        .as_ref()
                        .is_some_and(is_rate_limit)
                })
            }),
            extract_retry_after: Rc::new(move |_| {
                let inner = after.upgrade()?;
                let error = inner.last_send_error.borrow();
                retry_after_ms(error.as_ref()?)
            }),
            is_connected: None,
            random,
        })
    }

    /// `enqueueMessage`: the chat id carries its thread.
    pub(super) fn enqueue(
        &self,
        chat_id: &str,
        thread_ts: Option<&str>,
        body: Body,
        priority: f64,
    ) -> Task<Settled<()>> {
        let target = parse_slack_chat_id(chat_id);
        let uuid = (self.0.deps.random_uuid)().replace('-', "");
        let message = QueuedMessage {
            id: format!("msg_{}", sb_js::slice16(&uuid, 0, Some(12))),
            channel_id: target.channel_id,
            thread_ts: thread_ts.map(str::to_owned).or(target.thread_ts),
            body,
        };
        self.0.queue.enqueue(message, priority)
    }

    /// One `chat.postMessage` of the queue.
    async fn post_queued<const N: usize>(
        &self,
        members: [(&str, Value); N],
    ) -> Result<Value, SlackError> {
        self.0
            .rate_limiter
            .acquire("chat.postMessage", 1)
            .await
            .map_err(|e| SlackError::new(e.to_string()))?;
        self.client_now()?
            .call("chat.postMessage", object(members))
            .await
    }

    /// `processQueuedMessage`.
    async fn process_queued(self, msg: QueuedMessage) -> Result<(), SlackError> {
        if self.app().is_none() {
            return Err(SlackError::new("Slack client not initialized"));
        }
        let split = |content: &JsString| {
            chunk_text(content, MAX_SLACK_TEXT_CHUNK).map_err(|e| SlackError::new(e.to_string()))
        };
        let thread_ts = msg.thread_ts.as_deref();
        match msg.body {
            Body::Text(content) => {
                // Split, not cut; each non-empty chunk in order.
                for chunk in split(&content)? {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.post_queued(post(&msg.channel_id, thread_ts, chunk))
                        .await?;
                }
            }
            Body::Markdown {
                content,
                attribution,
            } => {
                for chunk in split(&content)? {
                    if chunk.is_empty() {
                        continue;
                    }
                    let [channel, thread, text] = post(&msg.channel_id, thread_ts, chunk);
                    let posted = self
                        .post_queued([channel, thread, text, ("mrkdwn", true.into())])
                        .await?;
                    // A reaction arrives with the bare channel id and the message ts.
                    if let Some(attribution) = &attribution
                        && let Some(ts) = member(&posted, "ts").as_str()
                    {
                        let port = self.0.state.borrow().feedback_port.clone();
                        if let Some(port) = port {
                            port.record_response(
                                &msg.channel_id,
                                &ts.to_string_lossy(),
                                attribution.clone(),
                            );
                        }
                    }
                }
            }
            Body::File(data) => {
                self.0
                    .file_upload_limiter
                    .acquire("files.upload", 1)
                    .await
                    .map_err(|e| SlackError::new(e.to_string()))?;
                let upload = Upload {
                    channel_id: msg.channel_id,
                    file: data.file,
                    filename: data.filename,
                    initial_comment: data.initial_comment,
                    title: data.title,
                    thread_ts: msg.thread_ts,
                };
                self.client_now()?.upload(upload).await?;
            }
        }
        Ok(())
    }

    /// `sendText`.
    pub(super) async fn send_plain(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.client()?;
        self.enqueue(chat_id, None, Body::Text(text.clone()), 5.0)
            .await
    }

    /// `sendMarkdown`.
    pub(super) async fn send_formatted(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.client()?;
        let body = Body::Markdown {
            content: format_to_slack_mrkdwn(markdown),
            attribution: options.and_then(|o| o.response_attribution),
        };
        self.enqueue(chat_id, None, body, 5.0).await
    }

    /// `sendTypingIndicator`: Slack has none for bots. `return Promise.resolve()` takes its
    /// two ticks.
    pub async fn send_typing_indicator(&self, _chat_id: &str) -> Result<(), AppError> {
        let resolved = Task::pending();
        resolved.settle(());
        returned(resolved).await;
        Ok(())
    }

    /// `openModal`.
    pub async fn open_modal(&self, trigger_id: &str, view: Value) -> Result<(), AppError> {
        self.client()?;
        self.0
            .rate_limiter
            .acquire("views.open", 3)
            .await
            .map_err(|e| AppError::new(e.to_string()))?;
        let args = object([("trigger_id", trigger_id.into()), ("view", view)]);
        self.client_now()?.call("views.open", args).await?;
        Ok(())
    }

    /// `uploadFile`.
    pub async fn upload_file(
        &self,
        channel_id: &str,
        file: Rc<[u8]>,
        filename: &JsString,
        options: Option<UploadOptions>,
    ) -> Result<(), AppError> {
        self.client()?;
        let options = options.unwrap_or_default();
        let body = Body::File(FileData {
            file,
            filename: filename.clone(),
            initial_comment: options.initial_comment,
            title: options.title,
        });
        self.enqueue(channel_id, options.thread_ts.as_deref(), body, 2.0)
            .await
    }

    /// `callWithRateLimitRetry`: for the calls that bypass the queue, the queue's handling of a
    /// 429.
    pub(super) async fn with_rate_limit_retry(
        self,
        call: impl Fn() -> Task<Result<Value, SlackError>> + 'static,
    ) -> Result<Value, SlackError> {
        let mut attempt = 0.0;
        loop {
            match call().await {
                Ok(value) => return Ok(value),
                Err(error) => {
                    if !is_rate_limit(&error) || attempt >= MAX_RETRIES {
                        return Err(error);
                    }
                    attempt += 1.0;
                    let delay = retry_after_ms(&error).unwrap_or(RATE_LIMIT_BACKOFF_MS);
                    let meta: Meta = [
                        ("retryAfter", Value::from(delay)),
                        ("attempt", Value::from(attempt)),
                    ]
                    .into_iter()
                    .collect();
                    log(
                        Level::Warn,
                        "Slack rate limited (out-of-queue call), retrying",
                        meta,
                    );
                    sleep(delay).await;
                }
            }
        }
    }
}
