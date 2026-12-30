//! `orchestrator.test.ts` lines 5161-10490, the case no earlier unit ported.
//!
//! The original calls `silentStream` without a run clock, which takes the watchdog that is not
//! ported (no product path reaches it). Under a run clock the first-response window is also the
//! call's ceiling, so the case is run with the original's chunk times and stall window and a
//! first-response window longer than the stream. The expected outcomes are the original's, run
//! with these limits and a run clock.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use ag2_main_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderResponse, StreamCallback, TokenUsage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode, resolve_run_budget_policy};
use sb_kernel::agent_core::control::run_clock::{RunClock, open_run_clock};
use sb_kernel::agent_core::model::model_gateway::SilentStreamArgs;
use sb_rt::agent_core::control::clock::SystemClock;
use sb_session::agents::orchestrator_session_manager::Session;

/// A stream that says "a" at 40 ms, "b" at 80 ms and answers at 120 ms.
fn chunking(answer: ProviderResponse) -> Answer {
    Rc::new(move |_, on_chunk: Option<StreamCallback>| {
        let answer = answer.clone();
        Box::pin(async move {
            let on_chunk = on_chunk.unwrap();
            for chunk in ["a", "b"] {
                sb_rt::sleep(40.0).await;
                on_chunk(js(chunk));
            }
            sb_rt::sleep(40.0).await;
            Ok(answer)
        })
    })
}

/// The answer of one `silentStream` call and how often `chat` was asked.
async fn streamed(first_response_ms: f64, stall_ms: f64) -> (ProviderResponse, usize) {
    let fx = Fixture::new();
    let provider = Provider::named("streaming");
    let mut complete = response("stream complete", Vec::new());
    complete.usage = Some(TokenUsage {
        input_tokens: 1.0,
        output_tokens: 1.0,
        total_tokens: 2.0,
        ..TokenUsage::default()
    });
    provider
        .always(says("fallback"))
        .always_stream(chunking(complete));
    let mut options = fx.options_with(Vec::new());
    options.streaming_enabled = Some(true);
    options.stream_initial_timeout_ms = Some(first_response_ms);
    options.stream_stall_timeout_ms = Some(stall_ms);
    let orch = Orchestrator::new(options).unwrap();

    let seed = PolicySeed {
        stream_initial_timeout_ms: first_response_ms,
        stream_stall_timeout_ms: stall_ms,
        provider_first_response_ms: first_response_ms,
        task_inactivity_ms: 600_000.0,
        min_inactivity_over_stream_ratio: 2.0,
        output_token_cap: 1_000_000_000.0,
        cost_cap_usd: 1_000_000.0,
        task_hard_ms: None,
    };
    let policy = resolve_run_budget_policy(RunMode::Background, &seed).policy;
    let run_clock: Rc<dyn RunClock> = open_run_clock(Rc::new(SystemClock::new()), &policy);
    let session = Session {
        messages: Vec::new(),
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
    let answer = orch
        .silent_stream_for_tests(SilentStreamArgs {
            chat_id: "stream-chat".to_owned(),
            system_prompt: js("system"),
            session: Rc::new(RefCell::new(session)),
            provider: provider.clone() as Rc<dyn IAIProvider>,
            tool_definitions: Vec::new(),
            external_signal: None,
            on_liveness: None,
            run_clock: Some(Rc::new(run_clock) as Rc<dyn Any>),
            turn_context: None,
        })
        .await
        .unwrap();
    (answer, provider.chat_count())
}

/// keeps silent streaming alive while progress continues
#[test]
fn keeps_silent_streaming_alive_while_progress_continues() {
    run(|| async {
        // Each chunk re-arms the 50 ms stall window, so the 120 ms stream is not cut.
        let (answer, chats) = streamed(200.0, 50.0).await;
        assert_eq!(answer.text, js("stream complete"));
        assert_eq!(answer.usage.unwrap().total_tokens, 2.0);
        assert_eq!(chats, 0);

        // A stall window shorter than the gap between chunks cuts it.
        let (answer, chats) = streamed(200.0, 20.0).await;
        assert_eq!(answer.text, js("fallback"));
        assert_eq!(chats, 1);
    });
}
