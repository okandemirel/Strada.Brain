//! `tests/helpers/usage-ledger-harness.ts`. The process ledger (`createProviderUsageLedger`,
//! agent-core's) is a later unit, so a stand-in does what it does, as far as these tests look:
//! the token totals of the metrics and the rate limiter, the run's `onUsage`, and for a call no
//! run owns the cost-ledger row. The debit of a run's Budget in scope is agent-core's and is not
//! modelled. Scripted providers answer behind `IAIProvider`; `Chain` stands in for
//! `FallbackChainProvider` and collects superseded spend with the crate's `LostUsage`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use sb_budget::agents::providers::billed_call::{
    AskedModel, OnUsage, OwnerlessBilling, ProviderCallBilling, ProviderUsageLedger, RunBilling,
    ServedUsage, install_provider_usage_ledger,
};
use sb_budget::agents::providers::lost_usage::LostUsage;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason,
    StreamCallback, TokenUsage, ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::{AppError, CarriedUsage};
use sb_js::JsString;

#[derive(Clone, Debug, PartialEq)]
pub struct BookedCost {
    pub amount: f64,
    pub source: BudgetSource,
    pub metadata: CostMetadata,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Counted {
    pub input: u64,
    pub output: u64,
    pub daily_tokens: u64,
}

#[derive(Default)]
pub struct Harness {
    input: Cell<f64>,
    output: Cell<f64>,
    pub booked: RefCell<Vec<BookedCost>>,
}

impl ProviderUsageLedger for Harness {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let usage = &served.usage;
        self.input.set(self.input.get() + usage.input_tokens);
        self.output.set(self.output.get() + usage.output_tokens);
        let event = TaskUsageEvent {
            provider: served.provider.clone(),
            model: served.model.clone(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_creation_input_tokens: usage.cache_creation_input_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens,
        };
        match billing {
            ProviderCallBilling::Run(run) => {
                if let Some(on_usage) = &run.on_usage {
                    on_usage(event)?;
                }
            }
            ProviderCallBilling::Ownerless(owner) => {
                let cost = estimate_cost_with_cache(
                    &CacheableTokenUsage {
                        input_tokens: event.input_tokens,
                        output_tokens: event.output_tokens,
                        cache_creation_input_tokens: event.cache_creation_input_tokens,
                        cache_read_input_tokens: event.cache_read_input_tokens,
                        model: event.model.clone(),
                    },
                    &event.provider,
                );
                if cost > 0.0 {
                    self.booked.borrow_mut().push(BookedCost {
                        amount: cost,
                        source: owner.ownerless,
                        metadata: CostMetadata {
                            model: Some(event.model.unwrap_or(event.provider)),
                            tokens_in: Some(event.input_tokens),
                            tokens_out: Some(event.output_tokens),
                            trigger_name: Some(owner.purpose.clone()),
                            campaign_id: owner.campaign_id.clone(),
                            ..CostMetadata::default()
                        },
                    });
                }
            }
        }
        Ok(())
    }
}

impl Harness {
    /// The ledger of this test's thread; uninstalled when the test's thread ends.
    pub fn install() -> Rc<Self> {
        let harness = Rc::new(Self::default());
        install_provider_usage_ledger(Some(harness.clone()));
        harness
    }

    pub fn uninstall(&self) {
        install_provider_usage_ledger(None);
    }

    pub fn counted(&self) -> Counted {
        let (input, output) = (self.input.get() as u64, self.output.get() as u64);
        Counted {
            input,
            output,
            daily_tokens: input + output,
        }
    }
}

pub fn counted(input: u64, output: u64, daily_tokens: u64) -> Counted {
    Counted {
        input,
        output,
        daily_tokens,
    }
}

/// A run's `onUsage`, recording what reached it.
#[derive(Default, Clone)]
pub struct RunSink(pub Rc<RefCell<Vec<TaskUsageEvent>>>);

impl RunSink {
    pub fn billing(&self, purpose: &str) -> ProviderCallBilling {
        let events = self.0.clone();
        let on_usage: OnUsage = Rc::new(move |event| {
            events.borrow_mut().push(event);
            Ok(())
        });
        ProviderCallBilling::Run(RunBilling {
            purpose: purpose.to_owned(),
            on_usage: Some(on_usage),
            served: None,
        })
    }

    pub fn events(&self) -> Vec<TaskUsageEvent> {
        self.0.borrow().clone()
    }

    pub fn tokens(&self) -> Vec<(f64, f64)> {
        self.0
            .borrow()
            .iter()
            .map(|e| (e.input_tokens, e.output_tokens))
            .collect()
    }
}

pub fn interactive(purpose: &str) -> ProviderCallBilling {
    ProviderCallBilling::Run(RunBilling {
        purpose: purpose.to_owned(),
        on_usage: None,
        served: None,
    })
}

pub fn ownerless(purpose: &str, served: Option<AskedModel>) -> ProviderCallBilling {
    ProviderCallBilling::Ownerless(OwnerlessBilling {
        purpose: purpose.to_owned(),
        ownerless: BudgetSource::Daemon,
        campaign_id: None,
        served,
    })
}

pub fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        ..TokenUsage::default()
    }
}

pub fn response(
    text: &str,
    usage: TokenUsage,
    served: Option<(&str, Option<&str>)>,
) -> ProviderResponse {
    ProviderResponse {
        text: JsString::from(text),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(usage),
        served_by: served.map(|(provider, model)| ProviderServedBy {
            provider: provider.to_owned(),
            model: model.map(str::to_owned),
        }),
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn reply(text: &str, input: f64, output: f64) -> Result<ProviderResponse, AppError> {
    Ok(response(text, usage(input, output), None))
}

/// An error carrying `usage`, as `Object.assign(new Error(message), { usage })`.
pub fn spent_error(message: &str, spent: TokenUsage) -> AppError {
    let mut error = AppError::new(message.to_owned());
    error.spend = Some(Box::new(CarriedUsage {
        usage: Some(spent),
        usage_by: Vec::new(),
    }));
    error
}

pub fn text(value: &str) -> JsString {
    JsString::from(value)
}

pub fn messages() -> Vec<ConversationMessage> {
    vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(text("Sort these seed packets by sowing month.")),
    })]
}

/// What a provider was asked.
#[derive(Clone)]
pub struct Call {
    pub system: JsString,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<ToolDefinition>,
}

/// A provider answering its replies in order (the last repeats).
pub struct Scripted {
    name: String,
    streaming: bool,
    replies: Vec<Result<ProviderResponse, AppError>>,
    next: Cell<usize>,
    pub chats: RefCell<Vec<Call>>,
    pub streams: RefCell<Vec<Call>>,
}

impl Scripted {
    fn build(
        name: &str,
        streaming: bool,
        replies: Vec<Result<ProviderResponse, AppError>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            streaming,
            replies,
            next: Cell::new(0),
            chats: RefCell::default(),
            streams: RefCell::default(),
        })
    }

    pub fn new(name: &str, replies: Vec<Result<ProviderResponse, AppError>>) -> Rc<Self> {
        Self::build(name, false, replies)
    }

    pub fn streaming(name: &str, replies: Vec<Result<ProviderResponse, AppError>>) -> Rc<Self> {
        Self::build(name, true, replies)
    }

    fn answer(&self) -> Result<ProviderResponse, AppError> {
        let i = self.next.get();
        self.next.set(i + 1);
        self.replies[i.min(self.replies.len() - 1)].clone()
    }
}

fn capabilities(streaming: bool) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: 8192.0,
        streaming,
        vision: true,
        system_prompt: true,
        ..ProviderCapabilities::default()
    }
}

#[async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(self.streaming)
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.borrow_mut().push(Call {
            system: system_prompt.clone(),
            messages,
            tools,
        });
        assert!(
            !self.streaming,
            "chat() must not run when the provider streams"
        );
        self.answer()
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        let provider: Rc<dyn IStreamingProvider> = self.clone();
        self.streaming.then_some(provider)
    }
}

#[async_trait(?Send)]
impl IStreamingProvider for Scripted {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.streams.borrow_mut().push(Call {
            system: system_prompt.clone(),
            messages,
            tools,
        });
        let response = self.answer()?;
        on_chunk(response.text.clone());
        Ok(response)
    }
}

/// The part of `FallbackChainProvider` that decides who is billed: a member that throws or
/// answers nothing is passed over, an empty answer's spend is kept, and it rides on the reply
/// (naming the member that served) or on the error when nobody answers.
pub struct Chain {
    members: Vec<Rc<Scripted>>,
    meta: Vec<(String, Option<String>)>,
}

impl Chain {
    pub fn new(members: Vec<Rc<Scripted>>, meta: &[(&str, &str)]) -> Rc<Self> {
        let meta = if meta.is_empty() {
            members.iter().map(|m| (m.name(), None)).collect()
        } else {
            meta.iter()
                .map(|(p, m)| ((*p).to_owned(), Some((*m).to_owned())))
                .collect()
        };
        Rc::new(Self { members, meta })
    }
}

#[async_trait(?Send)]
impl IAIProvider for Chain {
    fn name(&self) -> String {
        "chain".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(false)
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let meta = self.meta.clone();
        let mut lost = LostUsage::new(Box::new(move |i| meta[i].clone()));
        let mut last = AppError::new("every provider answered empty".to_owned());
        for (i, member) in self.members.iter().enumerate() {
            let answered = member
                .chat(system_prompt, messages.clone(), tools.clone(), None)
                .await;
            match answered {
                Ok(mut r) if !r.text.is_empty() => {
                    r.served_by = Some(ProviderServedBy {
                        provider: self.meta[i].0.clone(),
                        model: self.meta[i].1.clone(),
                    });
                    return Ok(lost.on_response(r));
                }
                Ok(r) => {
                    if let Some(usage) = &r.usage {
                        lost.add(i, usage);
                    }
                }
                Err(error) => last = error,
            }
        }
        Err(lost.on_error(last))
    }
}
