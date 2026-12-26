//! Connecting, disconnecting, the client's events and the relogin after a lost session.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::confirmation_payload::CONFIRMATION_NOT_ANSWERED;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Level, MetaValue};
use sb_rt::{Thrown, detach, set_timeout, start, yield_now};

use super::client::ClientEvent;
use super::{DiscordChannel, log};

const MAX_RECONNECT_ATTEMPTS: f64 = 10.0;
const RECONNECT_BASE_DELAY_MS: f64 = 1000.0;
const RECONNECT_MAX_DELAY_MS: f64 = 60_000.0;

impl DiscordChannel {
    /// `client.user?.tag`, as a template writes it.
    fn tag_text(&self) -> String {
        match self.0.client.user() {
            None => "undefined".to_owned(),
            Some(user) => user.tag.unwrap_or_else(|| "null".to_owned()),
        }
    }

    pub(super) async fn open(&self) -> Result<(), AppError> {
        log(Level::Info, "Starting Discord bot...", [])?;

        let this = self.clone();
        start(async move { this.0.client.login(&this.0.token).await }).await?;
        self.0.state.borrow_mut().is_connected = true;

        if !self.0.options.slash_commands.is_empty() {
            start(self.clone().register_slash_commands()).await?;
        }

        log(
            Level::Info,
            format!("Discord bot connected as {}", self.tag_text()),
            [],
        )
    }

    pub(super) async fn close(&self) -> Result<(), AppError> {
        log(Level::Info, "Stopping Discord bot...", [])?;
        let (reconnect, interval) = {
            let mut state = self.0.state.borrow_mut();
            state.is_connected = false;
            state.shutting_down = true;
            (state.reconnect_timer.take(), state.queue_interval.take())
        };
        // An intentional shutdown: no reconnection, no queue processor.
        for timer in [reconnect, interval].into_iter().flatten() {
            timer.clear();
        }

        // Nothing will settle what is queued or waiting for a retry, so it is rejected.
        self.0
            .queue
            .reject_retry_timers("Discord channel disconnected");
        self.0.queue.reject_all("Discord channel disconnected");

        // Nobody answered the confirmations.
        let pending = std::mem::take(&mut self.0.state.borrow_mut().pending_confirmations);
        for (_, confirmation) in pending {
            confirmation.settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
        }

        // A walk of a live map: a stream added while an edit waits is edited too.
        let mut seen = 0;
        loop {
            let next = self
                .0
                .state
                .borrow()
                .streaming_messages
                .values()
                .find(|stream| stream.order > seen)
                .cloned();
            let Some(stream) = next else { break };
            seen = stream.order;
            stream.buffer.clear_on_disconnect();
            // Errors of this cleanup are ignored.
            let _ =
                start(async move { stream.message.edit(JsString::from("*Message ended*")).await })
                    .await;
        }

        {
            let mut state = self.0.state.borrow_mut();
            state.streaming_messages.clear();
            state.reply_callbacks.clear();
            state.reply_tokens.clear();
        }

        self.0.rate_limiter.dispose();

        let client = self.0.client.clone();
        start(async move { client.destroy().await }).await
    }

    /// A relogin with exponential backoff, once the client has given up.
    fn schedule_reconnect(&self) -> Result<(), AppError> {
        let attempts = {
            let state = self.0.state.borrow();
            if state.shutting_down || state.reconnect_timer.is_some() {
                return Ok(());
            }
            state.reconnect_attempts
        };

        if attempts >= MAX_RECONNECT_ATTEMPTS {
            return log(
                Level::Error,
                "Discord reconnection gave up after max attempts",
                [("attempts", attempts.into())],
            );
        }

        let delay = (RECONNECT_BASE_DELAY_MS * 2_f64.powf(attempts)).min(RECONNECT_MAX_DELAY_MS);
        self.0.state.borrow_mut().reconnect_attempts += 1.0;

        log(
            Level::Info,
            "Scheduling Discord reconnection",
            [
                ("attempt", (attempts + 1.0).into()),
                ("delayMs", delay.into()),
            ],
        )?;

        let this = self.clone();
        let timer = set_timeout(delay, move || {
            {
                let mut state = this.0.state.borrow_mut();
                state.reconnect_timer = None;
                if state.shutting_down {
                    return;
                }
            }
            let this = this.clone();
            let login = {
                let this = this.clone();
                start(async move { this.0.client.login(&this.0.token).await })
            };
            detach("discord reconnection", async move {
                let thrown = |e: AppError| Thrown(e.message);
                match login.await {
                    Ok(()) => {
                        this.0.state.borrow_mut().is_connected = true;
                        log(Level::Info, "Discord reconnected", []).map_err(thrown)
                    }
                    Err(error) => {
                        // The rejection passes the `then` before it reaches the `catch`.
                        yield_now().await;
                        let attempts = this.0.state.borrow().reconnect_attempts;
                        log(
                            Level::Error,
                            "Discord reconnection attempt failed",
                            [
                                ("attempt", attempts.into()),
                                ("error", error.message.into()),
                            ],
                        )
                        .and_then(|()| this.schedule_reconnect())
                        .map_err(thrown)
                    }
                }
            });
        });
        self.0.state.borrow_mut().reconnect_timer = Some(timer);
        Ok(())
    }

    pub(super) fn setup_event_handlers(&self) {
        // The client holds the listener, so it holds the channel weakly.
        let channel = Rc::downgrade(&self.0);
        self.0.client.on(Rc::new(move |event| {
            if let Some(inner) = channel.upgrade() {
                DiscordChannel(inner).handle_event(event);
            }
        }));
    }

    fn handle_event(&self, event: ClientEvent) {
        let done = match event {
            ClientEvent::Ready => self.ready(),
            ClientEvent::Error { message } => log(
                Level::Error,
                "Discord client error",
                [("error", message.into())],
            ),
            ClientEvent::Warn { info } => log(
                Level::Warn,
                "Discord client warning",
                [("info", info.into())],
            ),
            // The shard lifecycle: the client reconnects by itself in most cases.
            ClientEvent::ShardDisconnect { code, shard_id } => log(
                Level::Warn,
                "Discord shard disconnected",
                [
                    ("shardId", shard_id.into()),
                    (
                        "code",
                        code.map_or(MetaValue::Data(Value::Undefined), MetaValue::from),
                    ),
                ],
            ),
            ClientEvent::ShardReconnecting { shard_id } => log(
                Level::Info,
                "Discord shard reconnecting",
                [("shardId", shard_id.into())],
            ),
            ClientEvent::ShardResume {
                shard_id,
                replayed_events,
            } => log(
                Level::Info,
                "Discord shard resumed",
                [
                    ("shardId", shard_id.into()),
                    ("replayedEvents", replayed_events.into()),
                ],
            ),
            // Fatal: the session was invalidated and the client gives up.
            ClientEvent::Invalidated => log(
                Level::Error,
                "Discord session invalidated; scheduling reconnection",
                [],
            )
            .and_then(|()| {
                self.0.state.borrow_mut().is_connected = false;
                self.schedule_reconnect()
            }),
            ClientEvent::Interaction(interaction) => {
                let _ = start(self.clone().on_interaction(interaction));
                Ok(())
            }
            ClientEvent::Message(message) => {
                let _ = start(self.clone().on_message_create(message));
                Ok(())
            }
            ClientEvent::ReactionAdd {
                reaction,
                user_id,
                user_bot,
            } => {
                let _ = start(self.clone().on_reaction_add(reaction, user_id, user_bot));
                Ok(())
            }
        };
        if let Err(error) = done {
            sb_rt::uncaught(Thrown(error.message));
        }
    }

    fn ready(&self) -> Result<(), AppError> {
        // A successful (re)connect clears the backoff.
        let timer = {
            let mut state = self.0.state.borrow_mut();
            state.reconnect_attempts = 0.0;
            state.is_connected = true;
            state.reconnect_timer.take()
        };
        if let Some(timer) = timer {
            timer.clear();
        }
        log(
            Level::Info,
            format!("Discord bot logged in as {}", self.tag_text()),
            [],
        )
    }
}
