//! Overlapping calls of one chain, with the microtask of each step.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse,
    StopReason, StreamCallback, TokenUsage, ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::fallback_chain::*;
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, date_now, set_timeout, sleep, start};

use super::values::*;

#[derive(Clone, Default)]
struct Trace(Rc<TraceState>);

#[derive(Default)]
struct TraceState {
    begun: Cell<f64>,
    turn: Cell<f64>,
    generation: Cell<u64>,
    steps: RefCell<Vec<Value>>,
}

impl Trace {
    /// Counts the microtasks since the last step.
    fn step<const N: usize>(&self, what: [Value; N]) {
        let state = &self.0;
        let mut step = vec![
            Value::Number(date_now() - state.begun.get()),
            Value::Number(state.turn.get()),
        ];
        step.extend(what);
        state.steps.borrow_mut().push(Value::Array(step));
        let mine = state.generation.get() + 1;
        state.generation.set(mine);
        state.turn.set(0.0);
        let state = state.clone();
        start(async move {
            for _ in 0..90 {
                sb_rt::yield_now().await;
                if mine != state.generation.get() {
                    return;
                }
                state.turn.set(state.turn.get() + 1.0);
            }
        });
    }
}

pub fn message_of(v: &Value) -> ConversationMessage {
    if text(v, "role") == "assistant" {
        return ConversationMessage::Assistant(AssistantMessage {
            content: js(v, "content"),
            tool_calls: None,
            stop_reason: None,
        });
    }
    let block = |b: &Value| match text(b, "type").as_str() {
        "text" => MessageContent::Text {
            text: js(b, "text"),
        },
        "image" => MessageContent::Image {
            source: ImageSource::Base64 {
                media_type: "image/png".to_owned(),
                data: "AA==".to_owned(),
            },
        },
        _ => MessageContent::ToolResult {
            tool_use_id: text(b, "tool_use_id").into(),
            content: js(b, "content"),
            is_error: None,
        },
    };
    let content = match v.get("content") {
        Some(Value::Array(blocks)) => UserContent::Blocks(blocks.iter().map(block).collect()),
        _ => UserContent::Text(js(v, "content")),
    };
    ConversationMessage::User(UserMessage { content })
}

fn message_json(m: &ConversationMessage) -> Value {
    let block = |b: &MessageContent| match b {
        MessageContent::Text { text } => {
            obj([("type", s("text")), ("text", Value::String(text.clone()))])
        }
        MessageContent::ToolResult {
            tool_use_id,
            content,
            ..
        } => obj([
            ("type", s("tool_result")),
            ("tool_use_id", tool_use_id.clone()),
            ("content", Value::String(content.clone())),
        ]),
        _ => obj([
            ("type", s("image")),
            (
                "source",
                obj([
                    ("type", s("base64")),
                    ("media_type", s("image/png")),
                    ("data", s("AA==")),
                ]),
            ),
        ]),
    };
    let content = match m {
        ConversationMessage::Assistant(m) => Value::String(m.content.clone()),
        ConversationMessage::User(m) => match &m.content {
            UserContent::Text(text) => Value::String(text.clone()),
            UserContent::Blocks(blocks) => Value::Array(blocks.iter().map(block).collect()),
        },
    };
    obj([("role", s(m.role())), ("content", content)])
}

struct Member {
    spec: Value,
    at: Cell<usize>,
    trace: Trace,
}

impl Member {
    async fn run(
        &self,
        messages: Vec<ConversationMessage>,
        on_chunk: Option<StreamCallback>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let options = options.unwrap_or_default();
        let acts = list(&self.spec, "acts");
        let act = &acts[self.at.get().min(acts.len() - 1)];
        self.at.set(self.at.get() + 1);
        let name = || s(self.name());
        self.trace.step([
            s("call"),
            name(),
            on_chunk.is_some().into(),
            Value::Array(messages.iter().map(message_json).collect()),
        ]);
        let ms = num(act, "ms").unwrap();
        if let (Some(status), Some(on_backoff)) = (num(act, "backoff"), &options.hooks.on_backoff) {
            on_backoff(BackoffInfo {
                status,
                delay_ms: ms,
                rate_limit: None,
            });
        }
        if ms > 0.0 {
            sleep(ms).await;
        }
        if let (Some(chunk), Some(on_chunk)) = (act.get("chunk"), &on_chunk) {
            on_chunk(chunk.as_str().unwrap().clone());
        }
        if flag(act, "hang") == Some(true) {
            let never: Task<()> = Task::pending();
            never.await;
        }
        let what = if act.get("fail").is_some() {
            "throws"
        } else {
            "returns"
        };
        let aborted = options.signal.as_ref().is_some_and(AbortSignal::aborted);
        self.trace.step([s(what), name(), aborted.into()]);
        if let Some(fail) = act.get("fail") {
            return Err(error_of(fail));
        }
        Ok(ProviderResponse {
            text: js(act, "text"),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 2.0,
                total_tokens: 3.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Member {
    fn name(&self) -> String {
        text(&self.spec, "name")
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 100.0,
            streaming: flag(&self.spec, "streaming").unwrap(),
            tool_calling: true,
            vision: flag(&self.spec, "vision").unwrap(),
            system_prompt: true,
            first_response_timeout_ms: num(&self.spec, "budget"),
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.run(messages, None, options).await
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        (flag(&self.spec, "streaming") == Some(true)).then_some(self as _)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Member {
    async fn chat_stream(
        &self,
        _system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.run(messages, Some(on_chunk), options).await
    }
}

/// Starts call `i` and traces how it ends.
fn begin_call(
    chain: Rc<FallbackChainProvider>,
    trace: Trace,
    i: f64,
    call: &Value,
    signals: [AbortSignal; 2],
) {
    trace.step([s("start"), i.into()]);
    let messages = list(call, "messages").iter().map(message_of).collect();
    let options = Some(ProviderCallOptions {
        external_signal: Some(signals[0].clone()),
        signal: Some(AbortSignal::any(&signals)),
        ..ProviderCallOptions::default()
    });
    let stream = flag(call, "stream") == Some(true);
    let heard = trace.clone();
    let asked = start(async move {
        let system = JsString::from("s");
        if stream {
            let on_chunk: StreamCallback =
                Rc::new(move |c| heard.step([s("chunk"), i.into(), Value::String(c)]));
            chain
                .chat_stream(&system, messages, Vec::new(), on_chunk, options)
                .await
        } else {
            chain.chat(&system, messages, Vec::new(), options).await
        }
    });
    start(async move {
        match asked.await {
            Ok(r) => {
                let by = r.served_by.as_ref().map(served_json);
                trace.step([s("done"), i.into(), Value::String(r.text), or_null(by)]);
            }
            Err(e) => trace.step([s("failed"), i.into(), s(e.name), s(e.message)]),
        }
    });
}

pub async fn overlap(input: &Value) -> Value {
    let trace = Trace::default();
    trace.0.begun.set(date_now());
    let health = new_health();
    for before in list(input, "before") {
        let words: Vec<String> = before
            .as_array()
            .unwrap()
            .iter()
            .filter_map(string)
            .collect();
        match words[0].as_str() {
            "recordOverloaded" => health.record_overloaded(&words[1], &words[2]),
            "recordQuotaExhausted" => health.record_quota_exhausted(&words[1], &words[2]),
            _ => health.record_failure(&words[1], &words[2]),
        }
    }
    let skip = num(input, "skip").unwrap();
    if skip > 0.0 {
        sleep(skip).await;
    }
    let member = |spec: &Value| {
        Rc::new(Member {
            spec: spec.clone(),
            at: Cell::new(0),
            trace: trace.clone(),
        }) as Rc<dyn IAIProvider>
    };
    let notice = |kind: &'static str| -> Option<ModelNotice> {
        let trace = trace.clone();
        Some(Rc::new(move |p: &str, m: &str| {
            trace.step([s(kind), s(p), s(m)])
        }))
    };
    let meta = |m: &Value| ChainAttemptMeta {
        provider: text(m, "provider"),
        model: text(m, "model"),
        newcomer: flag(m, "newcomer"),
    };
    let options = FallbackChainOptions {
        attempt_timeout_ms: num(input, "timeout"),
        attempt_meta: list(input, "meta").iter().map(meta).collect(),
        on_model_unresponsive: notice("unresponsive").map(|tell| -> SilenceNotice {
            Rc::new(move |p, m| {
                tell(p, m);
                Ok(())
            })
        }),
        on_model_responsive: notice("responsive"),
        on_member_failure: notice("failure"),
    };
    let members = list(input, "members").iter().map(member).collect();
    let chain = Rc::new(FallbackChainProvider::new(members, options, &health).unwrap());
    for (i, call) in list(input, "calls").iter().enumerate() {
        let (i, call) = (i as f64, call.clone());
        let [caller, stall] = [AbortController::new(), AbortController::new()].map(Rc::new);
        let signals = [caller.signal().clone(), stall.signal().clone()];
        let (at, timed) = (num(&call, "at").unwrap(), call.clone());
        let (chain, mine) = (chain.clone(), trace.clone());
        let begin = move || begin_call(chain, mine, i, &call, signals);
        if at > 0.0 {
            set_timeout(at, begin);
        } else {
            begin();
        }
        for (key, what, controller) in [("cancelAt", "cancel", caller), ("stallAt", "stall", stall)]
        {
            if let Some(ms) = num(&timed, key) {
                let trace = trace.clone();
                set_timeout(ms, move || {
                    trace.step([s(what), i.into()]);
                    controller.abort(AbortReason::Aborted);
                });
            }
        }
    }
    sleep(400_000.0).await;
    let steps = trace.0.steps.borrow().clone();
    let ended = |v: &&Value| {
        let what = string(&v.as_array().unwrap()[2]);
        matches!(what.as_deref(), Some("done" | "failed"))
    };
    let open = list(input, "calls").len() - steps.iter().filter(ended).count();
    obj([
        ("trace", Value::Array(steps)),
        ("open", (open as f64).into()),
        ("health", entries(&health)),
        ("logs", log_lines()),
    ])
}
