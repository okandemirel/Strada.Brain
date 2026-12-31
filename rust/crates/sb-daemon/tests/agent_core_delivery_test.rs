//! `agent-core-delivery.test.ts`.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::rc::Rc;

use agent_core_support::rig::{Rig, Setup, advance_ms, obs, once, run};
use sb_daemon::agent_core::observation_types::{AgentObservation, ObservationSource as S};
use sb_daemon::agent_core::observers::index::UserActivityObserver;

fn build_failed() -> Vec<AgentObservation> {
    vec![obs(S::Build, "Build failed with 3 pending file(s)", 85.0)]
}

fn two_failures() -> Vec<AgentObservation> {
    let mut all = build_failed();
    all.push(obs(S::TaskOutcome, "Agent task failed: Fix SaveGame", 70.0));
    all
}

const NOTIFY: &str =
    r#"{"action":"notify","message":"Build is red again","reasoning":"tell them"}"#;
const ESCALATE: &str = r#"{"action":"escalate","question":"Deploy now?","reasoning":"need input"}"#;

fn pair(chat: &str, text: &str) -> (String, String) {
    (chat.to_owned(), text.to_owned())
}

#[test]
fn notify_goes_to_the_chat_the_user_last_wrote_from_never_to_the_unowned_agent_core_id() {
    run(async {
        let rig = Rig::with(once(build_failed()), NOTIFY);
        rig.core.on_user_activity(Some("chat-42"));
        rig.tick().await;
        assert_eq!(rig.sent(), [pair("chat-42", "Build is red again")]);
    });
}

#[test]
fn escalate_goes_to_the_operators_chat_with_its_prefix() {
    run(async {
        let rig = Rig::with(once(build_failed()), ESCALATE);
        rig.core.on_user_activity(Some("chat-42"));
        rig.tick().await;
        assert_eq!(
            rig.sent(),
            [pair("chat-42", "[Agent needs input] Deploy now?")]
        );
    });
}

#[test]
fn with_no_chat_known_yet_the_question_is_held_not_sent_into_the_void_and_delivered_once_one_is() {
    run(async {
        let rig = Rig::with(once(build_failed()), ESCALATE);
        rig.tick().await;
        assert!(rig.sent().is_empty());

        rig.core.on_user_activity(Some("chat-7"));
        rig.tick().await;
        assert_eq!(
            rig.sent(),
            [pair("chat-7", "[Agent needs input] Deploy now?")]
        );
        // Delivering what was already decided costs no second reasoning call.
        assert_eq!(rig.llm.calls(), 1);

        rig.chat.sends.borrow_mut().clear();
        rig.tick().await;
        assert!(rig.sent().is_empty());
    });
}

#[test]
fn defer_keeps_every_actionable_observation_collected_with_the_top_one() {
    run(async {
        let rig = Rig::with(
            once(two_failures()),
            r#"{"action":"defer","deferMinutes":15,"reasoning":"later"}"#,
        );
        rig.tick().await;
        assert_eq!(rig.held_back(), ["build", "task-outcome"]);
    });
}

#[test]
fn a_notify_put_off_for_a_foreground_task_keeps_the_rest_of_the_batch_too() {
    run(async {
        let rig = Rig::with(
            once(two_failures()),
            r#"{"action":"notify","message":"two things broke","reasoning":"tell them"}"#,
        );
        rig.tasks.foreground.set(1.0);
        rig.tick().await;
        assert!(rig.sent().is_empty());
        assert_eq!(rig.held_back(), ["build", "task-outcome"]);
    });
}

#[test]
fn an_escalate_put_off_for_a_foreground_task_keeps_the_rest_of_the_batch_too() {
    run(async {
        let rig = Rig::with(
            once(two_failures()),
            r#"{"action":"escalate","question":"which first?","reasoning":"ask"}"#,
        );
        rig.tasks.foreground.set(1.0);
        rig.tick().await;
        assert_eq!(rig.held_back(), ["build", "task-outcome"]);
    });
}

#[test]
fn a_message_after_an_idle_spell_is_seen_as_the_user_returning() {
    run(async {
        let rig = Rig::new(Setup::default());
        rig.engine
            .register(Rc::new(UserActivityObserver::new(Some(60_000.0))));
        let said = || {
            rig.engine
                .collect()
                .iter()
                .map(|o| o.summary.to_string_lossy())
                .collect::<Vec<_>>()
                .join("|")
        };
        advance_ms(61_000);
        assert!(said().contains("idle"));

        rig.core.on_user_activity(Some("chat-1"));
        assert!(said().contains("returned"));
    });
}
