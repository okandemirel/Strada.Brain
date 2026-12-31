//! `agent-notifier.test.ts` (W9-03).

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::rc::Rc;

use agent_core_support::Chat;
use agent_core_support::rig::run;
use sb_daemon::agent_core::agent_notifier::{
    AgentNotificationOptions, AgentNotificationUrgency as Urgency, AgentNotifier,
    AgentNotifierConfig,
};

fn notifier() -> (Rc<Chat>, AgentNotifier) {
    let chat = Rc::new(Chat::default());
    let notifier = AgentNotifier::new(chat.clone(), "test-chat", AgentNotifierConfig::default());
    (chat, notifier)
}

fn with(urgency: Urgency) -> AgentNotificationOptions {
    AgentNotificationOptions {
        urgency: Some(urgency),
        ..AgentNotificationOptions::default()
    }
}

fn sent(chat: &Chat) -> Vec<(String, String)> {
    chat.sends
        .borrow()
        .iter()
        .map(|(c, t)| (c.clone(), t.to_string_lossy()))
        .collect()
}

#[test]
fn sends_high_urgency_action_notifications() {
    run(async {
        let (chat, notifier) = notifier();
        notifier
            .notify_action(
                &"Fixing build error in src/foo.cs".into(),
                &"Build failed".into(),
                with(Urgency::High),
            )
            .await;
        assert_eq!(
            sent(&chat),
            [(
                "test-chat".to_owned(),
                "[Agent] Fixing build error in src/foo.cs".to_owned()
            )]
        );
    });
}

#[test]
fn suppresses_low_and_medium_notifications_in_silent_first_mode() {
    run(async {
        let (chat, notifier) = notifier();
        notifier
            .notify_observation(
                &"Background check completed".into(),
                AgentNotificationOptions::default(),
            )
            .await;
        notifier
            .notify_action(
                &"Applied a low-priority cleanup".into(),
                &"reason".into(),
                with(Urgency::Low),
            )
            .await;
        assert!(sent(&chat).is_empty());
    });
}

#[test]
fn rate_limits_notifications() {
    run(async {
        let (chat, notifier) = notifier();
        for said in ["First", "Second"] {
            notifier
                .notify_action(&said.into(), &"reason".into(), with(Urgency::High))
                .await;
        }
        assert_eq!(sent(&chat).len(), 1);
    });
}

#[test]
fn bypasses_silence_and_rate_limits_for_hard_blockers() {
    run(async {
        let (chat, notifier) = notifier();
        notifier
            .notify_action(&"High signal".into(), &"reason".into(), with(Urgency::High))
            .await;
        notifier
            .notify_observation(
                &"Credential expired".into(),
                AgentNotificationOptions {
                    hard_blocker: Some(true),
                    ..with(Urgency::Medium)
                },
            )
            .await;
        assert_eq!(sent(&chat).len(), 2);
        assert_eq!(sent(&chat)[1].1, "[Agent] Credential expired");
    });
}

#[test]
fn handles_channel_errors_gracefully() {
    run(async {
        let (chat, notifier) = notifier();
        chat.fails.set(true);
        notifier
            .notify_action(&"Test".into(), &"reason".into(), with(Urgency::High))
            .await;
        assert_eq!(sent(&chat).len(), 1);
    });
}
