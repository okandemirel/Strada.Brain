//! `tests/helpers/usage-ledger-harness.ts`: the real process ledger over a real `RateLimiter` and
//! `MetricsCollector`, a recording cost ledger, and scripted providers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{OnUsage, install_provider_usage_ledger};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_engine::agent_core::engine::accounting::{
    CostBook, ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_js::JsString;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};

use crate::spy::{Promised, Spy};
use crate::test_helpers::CallArgs;

#[derive(Clone, Debug)]
pub struct BookedCost {
    pub amount: f64,
    pub source: BudgetSource,
    pub metadata: CostMetadata,
}

/// `UnifiedBudgetManager.recordCost`, recording.
#[derive(Default)]
struct Booked(RefCell<Vec<BookedCost>>);

impl CostBook for Booked {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(BookedCost {
            amount,
            source,
            metadata,
        });
        Ok(())
    }
}

/// A run's `onUsage` and what reached it.
pub struct RunSink {
    pub on_usage: OnUsage,
    pub events: Rc<RefCell<Vec<TaskUsageEvent>>>,
}

/// Tokens the counters saw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Counted {
    pub input: f64,
    pub output: f64,
    pub daily_tokens: f64,
}

pub struct UsageLedgerHarness {
    pub metrics: Rc<MetricsCollector>,
    pub rate_limiter: Rc<RateLimiter>,
    booked: Rc<Booked>,
}

/// Fails only as `new RateLimiter({})` would.
pub fn install_usage_ledger_harness() -> Result<UsageLedgerHarness, AppError> {
    let metrics = Rc::new(MetricsCollector::new());
    let rate_limiter = Rc::new(
        RateLimiter::new(RateLimitOptions::default(), None)
            .map_err(|e| AppError::new(e.to_string()))?,
    );
    let booked = Rc::new(Booked::default());
    install_provider_usage_ledger(Some(create_provider_usage_ledger(
        ProviderUsageLedgerDeps {
            metrics: Some(metrics.clone()),
            rate_limiter: Some(rate_limiter.clone()),
            budget: Some(booked.clone()),
        },
    )));
    Ok(UsageLedgerHarness {
        metrics,
        rate_limiter,
        booked,
    })
}

impl UsageLedgerHarness {
    /// What reached the cost ledger: the calls no run owns.
    pub fn booked(&self) -> Vec<BookedCost> {
        self.booked.0.borrow().clone()
    }

    pub fn run_sink(&self) -> RunSink {
        let events: Rc<RefCell<Vec<TaskUsageEvent>>> = Rc::default();
        let kept = events.clone();
        RunSink {
            on_usage: Rc::new(move |usage| {
                kept.borrow_mut().push(usage);
                Ok(())
            }),
            events,
        }
    }

    pub fn counted(&self) -> Counted {
        let total = self.metrics.get_snapshot(None).total_tokens;
        Counted {
            input: total.input,
            output: total.output,
            daily_tokens: self.rate_limiter.get_snapshot().tokens_today,
        }
    }

    pub fn uninstall(&self) {
        install_provider_usage_ledger(None);
    }
}

pub fn usage(input_tokens: f64, output_tokens: f64) -> TokenUsage {
    crate::tests::helpers::mock_provider::usage(input_tokens, output_tokens)
}

/// One scripted reply: text and the usage it bills (`None`: the provider sent none), or a throw.
#[derive(Clone, Debug)]
pub enum ScriptedReply {
    Reply {
        text: JsString,
        usage: Option<TokenUsage>,
    },
    Error(AppError),
}

/// The arguments of a scripted `chatStream`.
pub type StreamCallArgs = (
    JsString,
    Vec<ConversationMessage>,
    Vec<ToolDefinition>,
    StreamCallback,
    Option<ProviderCallOptions>,
);

/// One call's system prompt and messages.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptedCall {
    pub system: JsString,
    pub messages: Vec<ConversationMessage>,
}

/// What `chat` and `chatStream` share: the replies and the calls.
struct Script {
    replies: Vec<ScriptedReply>,
    at: Cell<usize>,
    calls: RefCell<Vec<ScriptedCall>>,
}

impl Script {
    fn next(
        &self,
        system: &JsString,
        messages: &[ConversationMessage],
    ) -> Result<ProviderResponse, AppError> {
        self.calls.borrow_mut().push(ScriptedCall {
            system: system.clone(),
            messages: messages.to_vec(),
        });
        let at = self.at.get();
        self.at.set(at + 1);
        // The last reply repeats.
        let Some(reply) = self.replies.get(at).or_else(|| self.replies.last()) else {
            let mut error = AppError::new("Cannot read properties of undefined (reading 'text')");
            "TypeError".clone_into(&mut error.name);
            return Err(error);
        };
        match reply {
            ScriptedReply::Error(error) => Err(error.clone()),
            ScriptedReply::Reply { text, usage } => Ok(ProviderResponse {
                text: text.clone(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: usage.clone(),
                served_by: None,
                meta: None,
                auxiliary_usage: None,
            }),
        }
    }
}

type Answer = Result<ProviderResponse, AppError>;

pub struct ScriptedProvider {
    pub name: String,
    pub capabilities: ProviderCapabilities,
    script: Rc<Script>,
    pub chat: Spy<CallArgs, Promised<Answer>>,
    /// Present on a streaming provider only.
    pub chat_stream: Option<Spy<StreamCallArgs, Promised<Answer>>>,
}

impl ScriptedProvider {
    /// Every call's system prompt and messages, in order.
    pub fn calls(&self) -> Vec<ScriptedCall> {
        self.script.calls.borrow().clone()
    }
}

/// A provider answering `replies` in order; `streaming` makes it a streaming provider.
pub fn scripted_provider(
    name: &str,
    replies: Vec<ScriptedReply>,
    streaming: bool,
) -> ScriptedProvider {
    let script = Rc::new(Script {
        replies,
        at: Cell::new(0),
        calls: RefCell::default(),
    });
    let chatting = script.clone();
    let chat = Spy::new(move |(system, messages, _, _): &CallArgs| {
        let answer = if streaming {
            Err(AppError::new(
                "chat() must not run when the provider streams",
            ))
        } else {
            chatting.next(system, messages)
        };
        Box::pin(std::future::ready(answer)) as Promised<Answer>
    });
    let chat_stream = streaming.then(|| {
        let streamed = script.clone();
        Spy::new(move |(system, messages, _, on_chunk, _): &StreamCallArgs| {
            let answer = streamed.next(system, messages);
            if let Ok(response) = &answer {
                on_chunk(response.text.clone());
            }
            Box::pin(std::future::ready(answer)) as Promised<Answer>
        })
    });
    ScriptedProvider {
        name: name.to_owned(),
        capabilities: ProviderCapabilities {
            max_tokens: 8192.0,
            streaming,
            structured_streaming: false,
            tool_calling: false,
            vision: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        },
        script,
        chat,
        chat_stream,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for ScriptedProvider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Answer {
        self.chat
            .call((system_prompt.clone(), messages, tools, options))
            .await
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        if self.chat_stream.is_some() {
            Some(self)
        } else {
            None
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for ScriptedProvider {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Answer {
        match &self.chat_stream {
            Some(stream) => {
                stream
                    .call((system_prompt.clone(), messages, tools, on_chunk, options))
                    .await
            }
            None => Err(AppError::new("provider.chatStream is not a function")),
        }
    }
}
