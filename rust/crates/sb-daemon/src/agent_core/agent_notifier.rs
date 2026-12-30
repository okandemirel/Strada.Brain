//! `agent-core/agent-notifier.ts`: proactive notifications about autonomous actions.
//! W9-03, owner list: written and never wired.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_js::JsString;
use sb_rt::{date_now, start};

use super::log;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentNotificationUrgency {
    Low = 1,
    Medium,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AgentNotificationOptions {
    pub urgency: Option<AgentNotificationUrgency>,
    pub hard_blocker: Option<bool>,
    pub final_completion: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifierMode {
    SilentFirst,
    Standard,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AgentNotifierConfig {
    pub mode: Option<NotifierMode>,
    pub min_chat_level: Option<AgentNotificationUrgency>,
    pub min_notification_interval_ms: Option<f64>,
}

pub struct AgentNotifier {
    channel: Rc<dyn IChannelAdapter>,
    chat_id: String,
    mode: NotifierMode,
    min_chat_level: AgentNotificationUrgency,
    min_notification_interval_ms: f64,
    last_notification_ms: Cell<f64>,
}

impl AgentNotifier {
    pub fn new(
        channel: Rc<dyn IChannelAdapter>,
        chat_id: impl Into<String>,
        config: AgentNotifierConfig,
    ) -> Self {
        Self {
            channel,
            chat_id: chat_id.into(),
            mode: config.mode.unwrap_or(NotifierMode::SilentFirst),
            min_chat_level: config
                .min_chat_level
                .unwrap_or(AgentNotificationUrgency::High),
            min_notification_interval_ms: config.min_notification_interval_ms.unwrap_or(30_000.0),
            last_notification_ms: Cell::new(0.0),
        }
    }

    /// Tells the user about an autonomous action, rate-limited.
    pub async fn notify_action(
        &self,
        action: &JsString,
        _reasoning: &JsString,
        options: AgentNotificationOptions,
    ) {
        if !self.should_notify(options) {
            return;
        }
        self.send(action, "AgentNotifier: failed to send notification")
            .await;
    }

    /// Tells the user about an important observation.
    pub async fn notify_observation(&self, summary: &JsString, options: AgentNotificationOptions) {
        if !self.should_notify(options) {
            return;
        }
        self.send(
            summary,
            "AgentNotifier: failed to send observation notification",
        )
        .await;
    }

    async fn send(&self, what: &JsString, failed: &str) {
        let mut text = JsString::from("[Agent] ");
        text.push(what);
        let (channel, chat) = (self.channel.clone(), self.chat_id.clone());
        let sent = start(async move { channel.send_text(&chat, &text).await }).await;
        if sent.is_err() {
            log::debug(failed, []);
        }
    }

    fn should_notify(&self, options: AgentNotificationOptions) -> bool {
        let urgency = options.urgency.unwrap_or(AgentNotificationUrgency::Medium);
        let bypass = options.hard_blocker == Some(true)
            || options.final_completion == Some(true)
            || urgency == AgentNotificationUrgency::Critical;
        if self.mode == NotifierMode::SilentFirst && !bypass && urgency < self.min_chat_level {
            return false;
        }
        let now = date_now();
        if !bypass && now - self.last_notification_ms.get() < self.min_notification_interval_ms {
            return false;
        }
        self.last_notification_ms.set(now);
        true
    }
}
