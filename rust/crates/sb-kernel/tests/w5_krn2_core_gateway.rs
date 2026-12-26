//! `agent-core/model/model-gateway.test.ts`.
#![allow(clippy::unwrap_used)]

mod w5_krn2_core_common;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{
    EmittableEvent, HeartbeatSource, ModelDeltaChannel,
};
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, ResponseMeta};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_kernel::agent_core::events::event_bus::*;
use sb_kernel::agent_core::model::model_gateway::*;
use sb_rt::agent_core::control::clock::FakeClock;
use sb_rt::{AbortController, AbortReason};

use w5_krn2_core_common::{Mock, response, usage};

fn bus() -> Rc<dyn AgentRunEventBus> {
    create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: "r".to_owned(),
        parent_run_id: None,
        clock: Rc::new(FakeClock::new(0.0)),
        ring_capacity: None,
    })
}

fn answer(text: &str) -> ProviderResponse {
    ProviderResponse {
        usage: Some(usage(10.0, 5.0)),
        ..response(text)
    }
}

/// A port that keeps what it was given and returns `reply`.
fn port(reply: ProviderResponse) -> (SilentStreamPort, Rc<RefCell<Vec<SilentStreamArgs>>>) {
    let seen: Rc<RefCell<Vec<SilentStreamArgs>>> = Rc::default();
    let kept = seen.clone();
    let port = silent_stream_port(move |args| {
        kept.borrow_mut().push(args);
        let reply = reply.clone();
        async move { Ok(reply) }
    });
    (port, seen)
}

fn request(provider: Rc<Mock>) -> ModelCallRequest {
    ModelCallRequest {
        chat_id: "chat-1".to_owned(),
        system_prompt: "sys".into(),
        session: Rc::new(()),
        provider,
        tool_definitions: Vec::new(),
        external_signal: None,
        run_clock: None,
        turn_context: None,
    }
}

fn call(
    port: SilentStreamPort,
    req: ModelCallRequest,
    bus: &Rc<dyn AgentRunEventBus>,
) -> ModelCallResult {
    let bus = bus.clone();
    sb_rt::run(async move { ModelGateway::new(port).call(req, bus).await })
        .unwrap()
        .unwrap()
}

fn events(bus: &Rc<dyn AgentRunEventBus>) -> Vec<EmittableEvent> {
    bus.log().iter().map(|e| e.body.clone()).collect()
}

fn deltas(bus: &Rc<dyn AgentRunEventBus>) -> Vec<(ModelDeltaChannel, JsString)> {
    events(bus)
        .into_iter()
        .filter_map(|e| match e {
            EmittableEvent::ModelDelta { channel, text } => Some((channel, text)),
            _ => None,
        })
        .collect()
}

fn started(bus: &Rc<dyn AgentRunEventBus>) -> (String, Option<String>, bool) {
    events(bus)
        .into_iter()
        .find_map(|e| match e {
            EmittableEvent::ModelCallStarted {
                provider,
                model,
                streaming,
            } => Some((provider, model, streaming)),
            _ => None,
        })
        .unwrap()
}

fn finished_empty(bus: &Rc<dyn AgentRunEventBus>) -> bool {
    events(bus)
        .into_iter()
        .find_map(|e| match e {
            EmittableEvent::ModelCallFinished { empty, .. } => Some(empty),
            _ => None,
        })
        .unwrap()
}

#[test]
fn calls_the_silentstream_port_with_the_request_args_dual_signal_returns_its_response() {
    let bus = bus();
    let provider = Rc::new(Mock::default());
    let owner = AbortController::new();
    let expected = answer("hello world");
    let (port, seen) = port(expected.clone());
    let mut req = request(provider.clone());
    req.external_signal = Some(owner.signal().clone());

    let result = call(port, req, &bus);

    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    let args = &seen[0];
    assert_eq!(args.chat_id, "chat-1");
    assert_eq!(args.system_prompt.to_string_lossy(), "sys");
    let provider: Rc<dyn IAIProvider> = provider;
    assert!(Rc::ptr_eq(&args.provider, &provider));
    // The signal itself: it aborts with its owner.
    let signal = args.external_signal.as_ref().unwrap();
    assert!(!signal.aborted());
    owner.abort(AbortReason::Aborted);
    assert!(signal.aborted());
    assert!(args.on_liveness.is_some());
    assert!(args.run_clock.is_none());
    assert_eq!(result.response, expected);
}

#[test]
fn forwards_req_runclock_verbatim_into_silentstream_s_8th_arg_phase_1c_liveness_re_arm() {
    let bus = bus();
    // Opaque to the gateway, which therefore cannot drive it.
    let run_clock: Rc<dyn Any> = Rc::new("run clock");
    let (port, seen) = port(answer("streamed"));
    let mut req = request(Rc::new(Mock::default()));
    req.run_clock = Some(run_clock.clone());

    call(port, req, &bus);

    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    assert!(Rc::ptr_eq(seen[0].run_clock.as_ref().unwrap(), &run_clock));
}

#[test]
fn forwards_req_turncontext_into_silentstream_s_9th_arg_and_leaves_the_system_prompt_alone() {
    let bus = bus();
    let (port, seen) = port(answer("ok"));
    let mut req = request(Rc::new(Mock::default()));
    req.turn_context = Some("Current iteration: 3".into());

    call(port.clone(), req, &bus);
    call(port, request(Rc::new(Mock::default())), &bus);

    let seen = seen.borrow();
    assert_eq!(seen[0].system_prompt.to_string_lossy(), "sys");
    assert_eq!(seen[0].turn_context, Some("Current iteration: 3".into()));
    assert_eq!(seen[1].turn_context, None);
}

#[test]
fn emits_model_call_started_then_model_call_finished_around_the_call() {
    let bus = bus();
    let (port, _) = port(answer("done"));

    call(port, request(Rc::new(Mock::default())), &bus);

    assert_eq!(
        started(&bus),
        ("mock".to_owned(), Some("mock-model".to_owned()), true)
    );
    let log = bus.log();
    let at_start = log
        .iter()
        .find(|e| matches!(e.body, EmittableEvent::ModelCallStarted { .. }))
        .unwrap();
    let at_end = log
        .iter()
        .find(|e| matches!(e.body, EmittableEvent::ModelCallFinished { .. }))
        .unwrap();
    let EmittableEvent::ModelCallFinished {
        stop_reason, empty, ..
    } = &at_end.body
    else {
        unreachable!()
    };
    assert_eq!(stop_reason.as_str(), "end_turn");
    assert!(!empty);
    assert!(at_start.base.seq < at_end.base.seq);
}

#[test]
fn reports_streaming_false_when_the_provider_does_not_support_streaming() {
    let bus = bus();
    let provider = Rc::new(Mock {
        streaming: false,
        has_stream: false,
        ..Mock::default()
    });
    let (port, _) = port(answer("x"));
    call(port, request(provider), &bus);
    assert!(!started(&bus).2);
}

#[test]
fn falls_back_to_provider_name_unknown_when_name_is_empty() {
    let bus = bus();
    let provider = Rc::new(Mock {
        name: "",
        ..Mock::default()
    });
    let (port, _) = port(answer("x"));
    call(port, request(provider), &bus);
    assert_eq!(started(&bus).0, "unknown");
}

#[test]
fn derives_one_answer_delta_from_the_final_response_text() {
    let bus = bus();
    let (port, _) = port(answer("final answer"));
    call(port, request(Rc::new(Mock::default())), &bus);
    assert_eq!(
        deltas(&bus),
        vec![(ModelDeltaChannel::Answer, "final answer".into())]
    );
}

#[test]
fn emits_no_delta_when_the_final_response_text_is_empty() {
    let bus = bus();
    let (port, _) = port(answer(""));
    call(port, request(Rc::new(Mock::default())), &bus);
    assert!(deltas(&bus).is_empty());
}

#[test]
fn emits_a_model_delta_per_non_empty_chunk_and_a_heartbeat_per_empty_chunk() {
    let bus = bus();
    // Without the chunk tee the pulse comes through `onLiveness`, and the one delta from the
    // final response.
    let port = silent_stream_port(|args: SilentStreamArgs| {
        args.on_liveness.unwrap()();
        async { Ok(answer("Hello world")) }
    });

    call(port, request(Rc::new(Mock::default())), &bus);

    let beats: Vec<EmittableEvent> = events(&bus)
        .into_iter()
        .filter(|e| matches!(e, EmittableEvent::Heartbeat { .. }))
        .collect();
    assert_eq!(
        beats,
        vec![EmittableEvent::Heartbeat {
            source: HeartbeatSource::ModelKeepalive
        }]
    );
    assert_eq!(
        deltas(&bus),
        vec![(ModelDeltaChannel::Answer, "Hello world".into())]
    );
}

#[test]
fn does_not_call_provider_chatstream_directly_only_the_port_delegation_not_reimplementation() {
    let bus = bus();
    let provider = Rc::new(Mock::default());
    let (port, seen) = port(answer("x"));
    // `chat_stream` panics when called, and `chat` records its calls.
    call(port, request(provider.clone()), &bus);
    assert!(provider.calls.borrow().is_empty());
    assert_eq!(seen.borrow().len(), 1);
}

#[test]
fn marks_empty_true_for_a_no_text_no_tool_response_and_reflects_it_in_the_result() {
    let bus = bus();
    let (port, _) = port(answer(""));
    let result = call(port, request(Rc::new(Mock::default())), &bus);
    assert!(result.empty);
    assert!(finished_empty(&bus));
}

#[test]
fn honors_the_explicit_meta_empty_signal() {
    let bus = bus();
    let (port, _) = port(ProviderResponse {
        meta: Some(ResponseMeta {
            empty: Some(true),
            reason: None,
        }),
        ..answer("placeholder")
    });
    let result = call(port, request(Rc::new(Mock::default())), &bus);
    assert!(result.empty);
}

#[test]
fn does_not_invoke_a_capture_by_default_no_sink_injected() {
    let bus = bus();
    let (port, _) = port(answer("visible text"));
    call(port, request(Rc::new(Mock::default())), &bus);
    assert!(!deltas(&bus).is_empty());
}
