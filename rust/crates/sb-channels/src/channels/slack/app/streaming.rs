//! A message posted at once and edited as the answer grows.

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Level;
use sb_rt::start;

use super::chat_id::parse_slack_chat_id;
use super::lifecycle::{SlackChannel, error_meta, log};
use super::outbound::optional;
use crate::channels::slack::blocks::{create_streaming_block, object, split_long_text};
use crate::channels::slack::bolt::value::is_truthy;
use crate::channels::slack::bolt::{SlackError, member};
use crate::channels::slack::formatters::format_to_slack_mrkdwn;
use crate::channels::slack::returned;

/// `StreamingMessage`; its `accumulatedText` is written and never read.
#[derive(Clone)]
pub(super) struct StreamingMessage {
    pub channel_id: String,
    pub message_ts: Value,
    pub finalized: bool,
}

impl SlackChannel {
    /// `startStreamingMessage`: the stream's id.
    pub(super) async fn stream_placeholder(&self, chat_id: &str) -> Result<String, AppError> {
        self.client()?;

        let uuid = (self.0.deps.random_uuid)().replace('-', "");
        let stream_id = format!("stream_{}", sb_js::slice16(&uuid, 0, Some(12)));

        let target = parse_slack_chat_id(chat_id);
        let thinking = JsString::from("⏳ Thinking...");
        let args = object([
            ("channel", target.channel_id.clone().into()),
            ("thread_ts", optional(target.thread_ts.as_deref())),
            ("blocks", Value::Array(create_streaming_block(&thinking))),
            ("text", thinking.into()),
        ]);
        let this = self.clone();
        let result = start(self.clone().with_rate_limit_retry(move || {
            let (this, args) = (this.clone(), args.clone());
            start(async move {
                this.0
                    .rate_limiter
                    .acquire("chat.postMessage", 1)
                    .await
                    .map_err(|e| SlackError::new(e.to_string()))?;
                returned(this.client_now()?.call("chat.postMessage", args)).await
            })
        }))
        .await?;

        let ts = member(&result, "ts");
        if !is_truthy(ts) {
            return Err(AppError::new("Failed to start streaming message"));
        }

        self.0.state.borrow_mut().streaming.insert(
            stream_id.clone(),
            StreamingMessage {
                channel_id: target.channel_id,
                message_ts: ts.clone(),
                finalized: false,
            },
        );
        Ok(stream_id)
    }

    fn open_stream(&self, stream_id: &str) -> Option<StreamingMessage> {
        self.app()?;
        let state = self.0.state.borrow();
        state
            .streaming
            .get(stream_id)
            .filter(|s| !s.finalized)
            .cloned()
    }

    /// `this.app!.client.chat.update(args)`.
    fn update_call(&self, args: Value) -> crate::channels::slack::bolt::Call {
        match self.client_now() {
            Ok(client) => client.call("chat.update", args),
            Err(error) => {
                let failed = sb_rt::Task::pending();
                failed.settle(Err(error));
                failed
            }
        }
    }

    /// `updateStreamingMessage`.
    pub(super) async fn stream_preview(&self, stream_id: &str, accumulated_text: &JsString) {
        let Some(stream) = self.open_stream(stream_id) else {
            return;
        };
        if !self.0.streaming_limiter.should_update() {
            return;
        }
        self.0.streaming_limiter.acquire().await;

        let head = accumulated_text.substring(0, Some(100));
        let text = if head.is_empty() {
            JsString::from("Streaming...")
        } else {
            head
        };
        let args = object([
            ("channel", stream.channel_id.into()),
            ("ts", stream.message_ts),
            (
                "blocks",
                Value::Array(create_streaming_block(accumulated_text)),
            ),
            ("text", text.into()),
        ]);
        let this = self.clone();
        let done = start(
            self.clone()
                .with_rate_limit_retry(move || this.update_call(args.clone())),
        )
        .await;
        if let Err(error) = done {
            log(
                Level::Warn,
                "Failed to update streaming message",
                error_meta(&error.message, [("streamId", stream_id.into())]),
            );
        }
    }

    /// `finalizeStreamingMessage`: the placeholder becomes the first chunk, the rest go into its
    /// thread.
    pub(super) async fn stream_finish(&self, stream_id: &str, final_text: &JsString) {
        let Some(stream) = self.open_stream(stream_id) else {
            return;
        };
        if let Some(entry) = self.0.state.borrow_mut().streaming.get_mut(stream_id) {
            entry.finalized = true;
        }

        let formatted = format_to_slack_mrkdwn(final_text);
        let chunks = split_long_text(&formatted, 2900);
        let first = chunks
            .first()
            .filter(|c| !c.is_empty())
            .cloned()
            .unwrap_or_else(|| final_text.substring(0, Some(2900)));

        let args = object([
            ("channel", stream.channel_id.clone().into()),
            ("ts", stream.message_ts.clone()),
            ("text", first.into()),
            ("blocks", Value::Undefined),
        ]);
        let this = self.clone();
        let done = start(
            self.clone()
                .with_rate_limit_retry(move || this.update_call(args.clone())),
        )
        .await;
        match done {
            Ok(_) => {
                for (i, chunk) in chunks.into_iter().enumerate().skip(1) {
                    let args = object([
                        ("channel", stream.channel_id.clone().into()),
                        ("thread_ts", stream.message_ts.clone()),
                        ("text", chunk.into()),
                        ("attachments", Value::Array(Vec::new())),
                    ]);
                    let this = self.clone();
                    // A chunk that fails drops no other.
                    let posted = start(self.clone().with_rate_limit_retry(move || {
                        let (this, args) = (this.clone(), args.clone());
                        start(async move {
                            this.0
                                .rate_limiter
                                .acquire("chat.postMessage", 1)
                                .await
                                .map_err(|e| SlackError::new(e.to_string()))?;
                            returned(this.client_now()?.call("chat.postMessage", args)).await
                        })
                    }))
                    .await;
                    if let Err(error) = posted {
                        log(
                            Level::Error,
                            "Failed to post streaming message chunk",
                            error_meta(
                                &error.message,
                                [
                                    ("streamId", stream_id.into()),
                                    ("chunkIndex", Value::from(i as f64)),
                                ],
                            ),
                        );
                    }
                }
            }
            Err(error) => {
                log(
                    Level::Error,
                    "Failed to finalize streaming message",
                    error_meta(&error.message, [("streamId", stream_id.into())]),
                );
            }
        }
        // Always: a finalized entry could be cleaned up by no later call.
        self.0.state.borrow_mut().streaming.remove(stream_id);
    }
}
