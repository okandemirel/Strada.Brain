//! A message that grows as text arrives: a placeholder that is edited in place.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_log::Level;
use sb_log::logger::error_value;
use sb_rt::start;

use super::client::{Outgoing, SentMessage};
use super::outbound::{DISCORD_MAX_MESSAGE_LENGTH, chunks};
use super::{DiscordChannel, log};
use crate::channels::discord::formatters::{format_to_discord_markdown, truncate_for_discord};
use crate::channels::streaming_buffer::{StreamingBuffer, StreamingBufferOptions};

#[derive(Clone)]
pub(super) struct Stream {
    pub order: u64,
    pub message: Rc<dyn SentMessage>,
    pub buffer: StreamingBuffer,
}

type Flushed = LocalFuture<'static, Result<(), AppError>>;

impl DiscordChannel {
    pub(super) async fn stream_start_message(
        &self,
        chat_id: &str,
    ) -> Result<Option<String>, AppError> {
        match self.place_stream(chat_id).await {
            Ok(stream_id) => Ok(stream_id),
            Err(error) => {
                let thrown = error_value(error.name, error.message, None, None, None);
                log(
                    Level::Error,
                    "Failed to start streaming message",
                    [("error", thrown)],
                )?;
                Ok(None)
            }
        }
    }

    async fn place_stream(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        start(self.0.rate_limiter.acquire()).await;
        let channel = self.fetch(chat_id).await?;
        let Some(channel) = channel.filter(|c| c.is_text_based()) else {
            return Ok(None);
        };

        let placeholder = Outgoing::Content(JsString::from("..."));
        let message = start(async move { channel.send(placeholder).await }).await?;
        let stream_id = (self.0.random_uuid)();

        // The buffer is held by the channel's map, so it holds the channel weakly.
        let flush = {
            let (channel, stream_id) = (Rc::downgrade(&self.0), stream_id.clone());
            Rc::new(move |text: JsString| -> Flushed {
                let (channel, stream_id) = (channel.upgrade(), stream_id.clone());
                Box::pin(async move {
                    match channel {
                        Some(inner) => DiscordChannel(inner).flush_stream(stream_id, text).await,
                        None => Ok(()),
                    }
                })
            })
        };
        let finalize = {
            let (channel, stream_id, chat_id) = (
                Rc::downgrade(&self.0),
                stream_id.clone(),
                chat_id.to_owned(),
            );
            Rc::new(move |text: JsString| -> Flushed {
                let (channel, stream_id, chat_id) =
                    (channel.upgrade(), stream_id.clone(), chat_id.clone());
                Box::pin(async move {
                    match channel {
                        Some(inner) => {
                            DiscordChannel(inner)
                                .finalize_stream(chat_id, stream_id, text)
                                .await
                        }
                        None => Ok(()),
                    }
                })
            })
        };
        let buffer = StreamingBuffer::new(StreamingBufferOptions {
            throttle_ms: 1000.0,
            on_flush: flush,
            on_finalize: Some(finalize),
            unref: false,
        });

        let mut state = self.0.state.borrow_mut();
        state.stream_order += 1;
        let order = state.stream_order;
        state.streaming_messages.insert(
            stream_id.clone(),
            Stream {
                order,
                message,
                buffer,
            },
        );
        Ok(Some(stream_id))
    }

    fn stream(&self, stream_id: &str) -> Option<Stream> {
        self.0
            .state
            .borrow()
            .streaming_messages
            .get(stream_id)
            .cloned()
    }

    /// An intermediate preview: one edited message, so it is cut to the message limit.
    async fn flush_stream(self, stream_id: String, text: JsString) -> Result<(), AppError> {
        let Some(stream) = self.stream(&stream_id) else {
            return Ok(());
        };
        start(self.0.rate_limiter.acquire()).await;
        let text = if text.is_empty() {
            JsString::from("...")
        } else {
            text
        };
        let truncated = truncate_for_discord(&text, DISCORD_MAX_MESSAGE_LENGTH, true);
        let edited = start(async move { stream.message.edit(truncated).await }).await;
        if let Err(error) = edited {
            log(
                Level::Debug,
                "Failed to update streaming message",
                [
                    ("streamId", stream_id.into()),
                    ("error", error.message.into()),
                ],
            )?;
        }
        Ok(())
    }

    /// The whole final text: the first chunk edits the placeholder, the rest follow.
    async fn finalize_stream(
        self,
        chat_id: String,
        stream_id: String,
        text: JsString,
    ) -> Result<(), AppError> {
        let Some(stream) = self.stream(&stream_id) else {
            return Ok(());
        };
        let chunks = chunks(&format_to_discord_markdown(&text))?;
        let delivered = self
            .deliver_final(&chat_id, &stream_id, stream, chunks)
            .await;
        self.0
            .state
            .borrow_mut()
            .streaming_messages
            .remove(&stream_id);
        delivered
    }

    async fn deliver_final(
        &self,
        chat_id: &str,
        stream_id: &str,
        stream: Stream,
        chunks: Vec<JsString>,
    ) -> Result<(), AppError> {
        // Empty final text leaves the placeholder as it is.
        let Some(first) = chunks.first().cloned() else {
            return Ok(());
        };

        start(self.0.rate_limiter.acquire()).await;
        let edited = start(async move { stream.message.edit(first).await }).await;
        if let Err(error) = &edited {
            log(
                Level::Debug,
                "Failed to edit streaming message on finalize",
                [
                    ("streamId", stream_id.into()),
                    ("error", error.message.as_str().into()),
                ],
            )?;
        }

        // An edit that applied leaves only the overflow; one that did not, everything.
        let skip = usize::from(edited.is_ok());
        let rest: Vec<JsString> = chunks.into_iter().skip(skip).collect();
        let sent = start(
            self.clone()
                .send_chunks_to_channel(chat_id.to_owned(), rest),
        )
        .await;
        match sent {
            Ok(_) => Ok(()),
            Err(error) if edited.is_ok() => Err(error),
            Err(_) => log(
                Level::Error,
                "Failed to finalize streaming message",
                [("streamId", stream_id.into())],
            ),
        }
    }

    pub(super) async fn stream_update_message(
        &self,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        let Some(stream) = self.stream(stream_id) else {
            return Ok(());
        };
        start(stream.buffer.update(accumulated_text.clone())).await
    }

    pub(super) async fn stream_finalize_message(
        &self,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        let Some(stream) = self.stream(stream_id) else {
            return Ok(());
        };
        start(stream.buffer.finalize(final_text.clone())).await
    }
}
