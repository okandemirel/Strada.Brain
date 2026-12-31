//! `hard-pinned-model-rejection.test.ts`. The seat a hard pin builds is not a chain, so the
//! orchestrator's classifier is the only one that judges its refusal. A run clock is handed to
//! the non-streaming call as well: the original's no-clock watchdog is not ported.
#![allow(clippy::unwrap_used)]

mod ag2_turns_support;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::Object;
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode, resolve_run_budget_policy};
use sb_kernel::agent_core::control::run_clock::{RunClock, open_run_clock};
use sb_kernel::agent_core::model::model_gateway::SilentStreamArgs;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::agent_core::control::clock::SystemClock;
use sb_session::agents::orchestrator_session_manager::Session;

const MODEL_ERROR: &str = "OpenCode (Zen/Go) API error 401: {\"type\":\"error\",\"error\":{\"type\":\"ModelError\",\"message\":\"Model stale-model-xyz is not supported\"}}";
const KEY_ERROR: &str = "OpenCode (Zen/Go) API error 401: invalid api key";

/// The bare seat named "opencode" that answers every call with `message`.
fn pinned_seat(message: &'static str) -> Rc<Model> {
    Model::named("opencode", true, failing(message), failing(message))
}

fn orchestrator(seat: &Rc<Model>, health: &ProviderHealthRegistry) -> Rc<Orchestrator> {
    let channel = Rc::new(Chan::default());
    let mut options = options(
        seat,
        Vec::new(),
        &channel,
        "/tmp/hard-pinned-model-rejection-test",
    );
    options.provider_health = health.clone();
    Orchestrator::new(options).unwrap()
}

fn message(role: &str, content: &str) -> Rc<Object> {
    let mut message = Object::new();
    message.insert("role", role);
    message.insert("content", content);
    Rc::new(message)
}

fn args(seat: &Rc<Model>) -> SilentStreamArgs {
    let seed = PolicySeed {
        stream_initial_timeout_ms: 600_000.0,
        stream_stall_timeout_ms: 600_000.0,
        provider_first_response_ms: 600_000.0,
        task_inactivity_ms: 600_000.0,
        min_inactivity_over_stream_ratio: 1.0,
        output_token_cap: 100_000.0,
        cost_cap_usd: 10.0,
        task_hard_ms: None,
    };
    let policy = resolve_run_budget_policy(RunMode::Background, &seed).policy;
    let run_clock: Rc<dyn RunClock> = open_run_clock(Rc::new(SystemClock::new()), &policy);
    let session = Session {
        messages: vec![message("user", "hi")],
        visible_messages: Some(Vec::new()),
        last_activity: 0.0,
        conversation_scope: None,
        profile_key: None,
        mixed_participants: None,
        memory_owner_id: None,
        post_setup_bootstrap_delivered: None,
        last_journal_snapshot: None,
        reflection_override_count: None,
        compaction_summary: None,
        last_input_tokens: None,
        consumed_write_rejections: None,
    };
    SilentStreamArgs {
        chat_id: "chat-pinned".to_owned(),
        system_prompt: js("system"),
        session: Rc::new(RefCell::new(session)),
        provider: seat.clone() as Rc<dyn IAIProvider>,
        tool_definitions: Vec::new(),
        external_signal: None,
        on_liveness: None,
        run_clock: Some(Rc::new(run_clock) as Rc<dyn Any>),
        turn_context: None,
    }
}

/// `(isAvailable, cooldownUntil ?? 0)` of the seat.
fn seat_health(health: &ProviderHealthRegistry) -> (bool, f64) {
    (
        health.is_available("opencode"),
        health
            .get_entry("opencode")
            .map_or(0.0, |entry| entry.cooldown_until()),
    )
}

/// The non-streaming call resolves although the seat refuses: an empty answer that says why.
async fn unanswered(orch: &Rc<Orchestrator>, seat: &Rc<Model>) {
    let answer = orch
        .clone()
        .silent_stream_fallback_for_tests(args(seat))
        .await
        .unwrap();
    assert!(answer.text.units().is_empty());
    let meta = answer.meta.unwrap();
    assert_eq!(meta.empty, Some(true));
    assert_eq!(meta.reason.as_deref(), Some("provider_failure"));
}

#[test]
fn non_streaming_call_the_seat_keeps_its_health() {
    run(async {
        let (seat, health) = (pinned_seat(MODEL_ERROR), health());
        let orch = orchestrator(&seat, &health);
        unanswered(&orch, &seat).await;
        assert!(seat.calls() > 0);
        assert_eq!(seat_health(&health), (true, 0.0));
        orch.dispose();
    });
}

#[test]
fn streaming_refusal_the_seat_keeps_its_health() {
    run(async {
        let (seat, health) = (pinned_seat(MODEL_ERROR), health());
        let orch = orchestrator(&seat, &health);
        let refused = orch.clone().silent_stream_for_tests(args(&seat)).await;
        assert!(refused.unwrap_err().message.contains("ModelError"));
        assert_eq!(seat_health(&health), (true, 0.0));
        orch.dispose();
    });
}

#[test]
fn a_key_the_gateway_refuses_is_still_benched_on_both_paths() {
    run(async {
        let (seat, first) = (pinned_seat(KEY_ERROR), health());
        let orch = orchestrator(&seat, &first);
        unanswered(&orch, &seat).await;
        assert!(!seat_health(&first).0);
        orch.dispose();

        let second = health();
        let orch = orchestrator(&seat, &second);
        let refused = orch.clone().silent_stream_for_tests(args(&seat)).await;
        assert!(refused.unwrap_err().message.contains("401"));
        assert!(!seat_health(&second).0);
        orch.dispose();
    });
}
