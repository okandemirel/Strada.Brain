//! The script's gateway, strategy and consensus cases.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::AppError;
use sb_contracts::CarriedUsage;
use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent};
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::events::event_bus::*;
use sb_kernel::agent_core::model::model_gateway::*;
use sb_kernel::agent_core::routing::consensus_manager::*;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::learning::learning_metrics::LearningMetrics;
use sb_rt::agent_core::control::clock::FakeClock;
use sb_rt::{AbortController, AbortReason, Task, Thrown, start, yield_now};

use super::json::*;

type Trace = Rc<RefCell<Vec<Value>>>;

fn say(trace: &Trace, line: impl Into<Value>) {
    trace.borrow_mut().push(line.into());
}

fn taken(trace: &Trace) -> Value {
    Value::Array(trace.borrow().clone())
}

/// Says `t` at every microtask until `done`.
fn ticker(trace: Trace, done: Rc<Cell<bool>>) {
    let _ = start(async move {
        for _ in 0..40 {
            if done.get() {
                break;
            }
            say(&trace, "t");
            yield_now().await;
        }
    });
}

struct Mock {
    name: String,
    model: Option<String>,
    streaming: bool,
    has_stream: bool,
    /// What `chat` does, by call.
    behaviours: Vec<Value>,
    calls: Cell<usize>,
    trace: Trace,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Mock {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.streaming,
            ..Default::default()
        }
    }

    fn model(&self) -> Option<String> {
        self.model.clone()
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        self.has_stream
            .then_some(self as Rc<dyn IStreamingProvider>)
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let call = self.calls.replace(self.calls.get() + 1);
        let behaviour = self.behaviours[call].clone();
        let options = options.unwrap();
        let messages: Vec<Value> = messages
            .iter()
            .map(|message| match message {
                ConversationMessage::User(user) => {
                    let UserContent::Text(content) = &user.content else {
                        panic!("text only")
                    };
                    out()
                        .set("role", "user")
                        .set("content", content.clone())
                        .done()
                }
                ConversationMessage::Assistant(_) => panic!("user only"),
            })
            .collect();
        let rest = out()
            .opt(
                "responseSchema",
                options.response_schema.map(|schema| {
                    out()
                        .set("name", schema.name.as_str())
                        .set("schema", Value::Object(schema.schema))
                        .done()
                }),
            )
            .done();
        let mut line = JsString::from("chat ");
        line.push(system_prompt);
        line.push_str(&format!(
            " {} {} {} {}",
            json(&Value::Array(messages)),
            tools.len(),
            json(&rest),
            if options.signal.is_some() {
                "signal"
            } else {
                "-"
            }
        ));
        say(&self.trace, line);
        let rejected: Task<String> = Task::pending();
        let message = text(&behaviour, "message");
        if let Some(signal) = &options.signal {
            let trace = self.trace.clone();
            let rejected = rejected.clone();
            let reject = text(&behaviour, "kind") == "rejectOnAbort";
            let message = message.clone();
            signal.add_listener(move |_| {
                say(&trace, "aborted");
                if reject {
                    rejected.settle(message);
                }
                Ok::<(), Thrown>(())
            });
        }
        for _ in 0..opt_num(&behaviour, "ticks").unwrap_or(0.0) as usize {
            yield_now().await;
        }
        match text(&behaviour, "kind").as_str() {
            "answer" => Ok(response(at(&behaviour, "response"))),
            "late" => {
                sb_rt::sleep(opt_num(&behaviour, "ms").unwrap_or(5.0)).await;
                Ok(response(at(&behaviour, "response")))
            }
            "throw" => Err(AppError::new(message)),
            "throwUsage" => {
                let mut error = AppError::new(message);
                error.spend = Some(Box::new(CarriedUsage {
                    usage: Some(usage(at(&behaviour, "usage"))),
                    usage_by: Vec::new(),
                }));
                Err(error)
            }
            "hang" => std::future::pending().await,
            _ => Err(AppError::new(rejected.await)),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Mock {
    async fn chat_stream(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: StreamCallback,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        panic!("the gateway calls the port only")
    }
}

fn response(v: &Value) -> ProviderResponse {
    ProviderResponse {
        text: js(v, "text").unwrap_or_default(),
        tool_calls: list(v, "toolCalls")
            .iter()
            .map(|call| ToolCall {
                id: text(call, "id").into(),
                name: text(call, "name"),
                input: at(call, "input")
                    .as_object()
                    .cloned()
                    .unwrap_or_default()
                    .into(),
                provider_metadata: None,
            })
            .collect(),
        stop_reason: StopReason::parse(&text(v, "stopReason")).unwrap(),
        usage: present(v, "usage").map(usage),
        served_by: present(v, "servedBy").map(|by| ProviderServedBy {
            provider: text(by, "provider"),
            model: opt_text(by, "model"),
        }),
        meta: present(v, "meta").map(|meta| ResponseMeta {
            empty: opt_flag(meta, "empty"),
            reason: None,
        }),
        auxiliary_usage: present(v, "auxiliaryUsage").map(usage),
    }
}

fn event(body: &EmittableEvent, recorded_usage: &Value) -> Value {
    match body {
        EmittableEvent::ModelCallStarted {
            provider,
            model,
            streaming,
        } => out()
            .set("type", "model.call.started")
            .set("provider", provider.as_str())
            .opt("model", model.as_deref())
            .set("streaming", *streaming)
            .done(),
        EmittableEvent::ModelDelta { channel, text } => out()
            .set("type", "model.delta")
            .set("channel", channel.as_str())
            .set("text", text.clone())
            .done(),
        EmittableEvent::Heartbeat { source } => out()
            .set("type", "heartbeat")
            .set("source", source.as_str())
            .done(),
        EmittableEvent::ModelCallFinished {
            stop_reason,
            empty,
            usage: told,
        } => {
            // The usage object itself goes on, so its members keep the recorded order.
            let recorded = Some(recorded_usage).filter(|v| !matches!(v, Value::Undefined));
            assert_eq!(told, &recorded.map(usage));
            out()
                .set("type", "model.call.finished")
                .set("stopReason", stop_reason.as_str())
                .set("empty", *empty)
                .opt("usage", recorded.cloned())
                .done()
        }
        other => panic!("unexpected event {other:?}"),
    }
}

struct Sink {
    trace: Trace,
    usage: Value,
}

impl LiveSink for Sink {
    fn id(&self) -> &str {
        "trace"
    }

    fn deliver(&self, stamped: &Rc<AgentEvent>) -> Result<(), Thrown> {
        say(
            &self.trace,
            format!(
                "event {} {}",
                stamped.base.seq,
                json(&event(&stamped.body, &self.usage))
            )
            .as_str(),
        );
        Ok(())
    }
}

pub async fn gateway(input: Value) -> Value {
    let trace = Trace::default();
    let done = Rc::new(Cell::new(false));
    let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: "run".to_owned(),
        parent_run_id: None,
        clock: Rc::new(FakeClock::new(5.0)),
        ring_capacity: None,
    });
    let _off = bus.add_sink(Rc::new(Sink {
        trace: trace.clone(),
        usage: at(at(&input, "response"), "usage").clone(),
    }));
    let provider: Rc<dyn IAIProvider> = Rc::new(Mock {
        name: text(&input, "name"),
        model: opt_text(&input, "model"),
        streaming: flag(&input, "streaming"),
        has_stream: flag(&input, "hasStream"),
        behaviours: Vec::new(),
        calls: Cell::new(0),
        trace: trace.clone(),
    });
    let session: SessionLike = Rc::new(1u8);
    let clock: Rc<dyn std::any::Any> = Rc::new(2u8);
    let owner = AbortController::new();

    let port: SilentStreamPort = {
        let trace = trace.clone();
        let (session, clock, provider) = (session.clone(), clock.clone(), provider.clone());
        let owner = owner.clone();
        let input = input.clone();
        silent_stream_port(move |args: SilentStreamArgs| {
            let line = format!(
                "stream {} {} {} {} {} {} {} ",
                args.chat_id,
                args.system_prompt,
                Rc::ptr_eq(&args.session, &session),
                Rc::ptr_eq(&args.provider, &provider),
                args.tool_definitions.len(),
                {
                    // The very signal the request carried: it aborts with its owner.
                    owner.abort(AbortReason::Aborted);
                    args.external_signal.as_ref().is_some_and(|s| s.aborted())
                },
                args.run_clock
                    .as_ref()
                    .is_some_and(|c| Rc::ptr_eq(c, &clock)),
            );
            let mut line = JsString::from(line);
            line.push(&args.turn_context.unwrap_or_else(|| "-".into()));
            let (trace, input) = (trace.clone(), input.clone());
            let on_liveness = args.on_liveness.unwrap();
            async move {
                say(&trace, line);
                for _ in 0..num(&input, "beats") as usize {
                    on_liveness();
                }
                yield_now().await;
                for _ in 0..opt_num(&input, "ticks").unwrap_or(0.0) as usize {
                    yield_now().await;
                }
                say(&trace, "stream resumes");
                match opt_text(&input, "error") {
                    Some(error) => Err(AppError::new(error)),
                    None => Ok(response(at(&input, "response"))),
                }
            }
        })
    };
    let gateway = Rc::new(ModelGateway::new(port));
    let request = ModelCallRequest {
        chat_id: "chat-1".to_owned(),
        system_prompt: "sys".into(),
        session,
        provider,
        tool_definitions: vec![ToolDefinition {
            name: "t".to_owned(),
            description: "d".into(),
            input_schema: Default::default(),
        }],
        external_signal: Some(owner.signal().clone()),
        run_clock: Some(clock),
        turn_context: present(&input, "turnContext").and_then(|_| js(&input, "turnContext")),
    };
    let call = {
        let bus = bus.clone();
        start(async move { gateway.call(request, bus).await })
    };
    say(&trace, "returned");
    ticker(trace.clone(), done.clone());
    let result = call.await;
    done.set(true);
    match result {
        Ok(result) => out()
            .set("empty", result.empty)
            .set("text", result.response.text)
            .set("trace", taken(&trace)),
        Err(error) => out()
            .set("thrown", error.message.as_str())
            .set("trace", taken(&trace)),
    }
    .done()
}

fn config(v: &Value) -> ConsensusConfig {
    ConsensusConfig {
        mode: ConsensusMode::parse(&text(v, "mode")).unwrap(),
        threshold: num(v, "threshold"),
        review_timeout_ms: opt_num(v, "reviewTimeoutMs")
            .unwrap_or(DEFAULT_CONSENSUS_CONFIG.review_timeout_ms),
    }
}

fn manager(config: ConsensusConfig) -> (ConsensusManager, ProviderHealthRegistry) {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    (
        ConsensusManager::new(config, health.clone()).unwrap(),
        health,
    )
}

pub fn should_consult(input: &Value) -> Value {
    manager(config(input))
        .0
        .should_consult(
            num(input, "confidence"),
            task(at(input, "task")),
            num(input, "count"),
        )
        .as_str()
        .into()
}

fn result_out(result: &ConsensusResult) -> Value {
    let usages = result.usages.as_ref().map(|usages| {
        Value::Array(
            usages
                .iter()
                .map(|u| {
                    out()
                        .opt("provider", u.provider.as_deref())
                        .opt("model", u.model.as_deref())
                        .set("inputTokens", u.input_tokens)
                        .set("outputTokens", u.output_tokens)
                        .opt("cacheCreationInputTokens", u.cache_creation_input_tokens)
                        .opt("cacheReadInputTokens", u.cache_read_input_tokens)
                        .done()
                })
                .collect(),
        )
    });
    out()
        .set("agreed", result.agreed)
        .set("strategy", result.strategy.as_str())
        .set("originalProvider", result.original_provider.as_str())
        .opt("reviewProvider", result.review_provider.as_deref())
        .opt("reasoning", result.reasoning.clone())
        .opt(
            "unanswered",
            result
                .unanswered
                .as_ref()
                .map(|u| out().set("error", u.error.as_str()).done()),
        )
        .opt("usages", usages)
        .done()
}

fn original(v: &Value) -> OriginalOutput {
    OriginalOutput {
        text: js(v, "text"),
        tool_calls: present(v, "toolCalls").map(|_| {
            list(v, "toolCalls")
                .iter()
                .map(|call| OriginalToolCall {
                    name: text(call, "name"),
                    input: at(call, "input").as_object().cloned().unwrap_or_default(),
                })
                .collect()
        }),
    }
}

pub async fn consensus(input: Value, logged: Rc<Cell<usize>>) -> Value {
    LearningMetrics::reset();
    let trace = Trace::default();
    let done = Rc::new(Cell::new(false));
    let reviewer = text(&input, "reviewer");
    let provider: Rc<dyn IAIProvider> = Rc::new(Mock {
        name: reviewer.clone(),
        model: None,
        streaming: false,
        has_stream: false,
        behaviours: list(&input, "behaviours").to_vec(),
        calls: Cell::new(0),
        trace: trace.clone(),
    });
    let (manager, health) = manager(config(at(&input, "config")));
    let manager = Rc::new(manager);
    let params = VerifyParams {
        original_output: original(at(&input, "original")),
        original_provider: "orig".to_owned(),
        task: task(at(&input, "task")),
        confidence: num(&input, "confidence"),
        review_provider: provider,
        prompt: js(&input, "prompt").unwrap_or_default(),
    };
    let pending = start(manager.clone().verify(params));
    say(&trace, "returned");
    ticker(trace.clone(), done.clone());
    let result = pending.await;
    done.set(true);
    let entry = health.get_entry(&reviewer).map(|entry| {
        let mut line = JsString::from(format!(
            "{} {} ",
            entry.status(),
            entry.consecutive_failures()
        ));
        line.push(&entry.last_error().unwrap_or_else(|| "-".into()));
        Value::String(line)
    });
    let stats = LearningMetrics::get_instance().get_consensus_stats();
    let mut metrics: Vec<Value> = vec![
        stats.total_verifications.into(),
        stats.agreement_rate.into(),
    ];
    for disagreement in stats.disagreements {
        let mut line = disagreement.strategy;
        line.push_str(" ");
        line.push(&disagreement.reasoning);
        metrics.push(Value::String(line));
    }
    out()
        .set("result", result_out(&result))
        .set("mode", manager.mode().as_str())
        .set("trace", taken(&trace))
        .set("health", entry.unwrap_or(Value::Null))
        .set("metrics", Value::Array(metrics))
        .set("logs", logs(&logged))
        .done()
}
