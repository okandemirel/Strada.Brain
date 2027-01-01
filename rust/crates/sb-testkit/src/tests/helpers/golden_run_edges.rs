//! `tests/helpers/golden-run-edges.ts`: the edges a golden run replaces, and the script its
//! provider walks.
//!
//! Where a golden file of the original declares `vi.mock` before its imports, the Rust test
//! calls [`scripted_provider_registry`] or [`scripted_seat`] before its runs; the channel and the
//! framework vault targets are replaced for every run ([`reset_edges`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    StreamCallback, TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelInteractive, IChannelReceiver, IChannelRichMessaging, IChannelSender,
    IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_js::JsString;
use sb_providers::agents::providers::provider_registry::HasCapabilityCell;
use sb_providers::agents::providers::selection::model_shape::CapabilityCell;
use sb_providers::agents::providers::test_edges;

use super::mock_channel::{MockChannelAdapter, MockChannelConfig};
use super::mock_provider::{MockAiProvider, MockProviderConfig, MockResponse, PartialResponse};

// ─── The script ──────────────────────────────────────────────────────────────

/// One provider call the script answered.
#[derive(Clone, Debug)]
pub struct ProviderCall {
    /// The chain seat that took the call, by its PROVIDER_CHAIN id.
    pub seat: String,
    pub system_prompt: JsString,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<ToolDefinition>,
}

/// The provider's answer, or the error the provider fails the call with.
#[derive(Clone)]
pub enum Reply {
    Answer(PartialResponse),
    Fail(AppError),
}

/// What is wrong with a call, if it is not this step.
pub type Check = Rc<dyn Fn(&ProviderCall) -> Option<String>>;

#[derive(Clone)]
pub struct Step {
    /// What the loop is doing when it makes this call.
    pub step: String,
    /// The seat the call must reach, by its PROVIDER_CHAIN id. The chain's first seat when unset.
    pub seat: Option<String>,
    pub check: Check,
    pub reply: Reply,
    /// How long the provider takes to answer this call, on top of any
    /// `GOLDEN_RUN_PROVIDER_DELAY_MS`.
    pub delay_ms: Option<f64>,
}

impl Step {
    pub fn new(
        step: &str,
        check: impl Fn(&ProviderCall) -> Option<String> + 'static,
        reply: Reply,
    ) -> Self {
        Self {
            step: step.to_owned(),
            seat: None,
            check: Rc::new(check),
            reply,
            delay_ms: None,
        }
    }
}

/// A pause before every provider answer, from the environment: the way to run a golden file on a
/// loaded machine without waiting for one.
fn provider_delay_from_env() -> f64 {
    let parsed = std::env::var("GOLDEN_RUN_PROVIDER_DELAY_MS")
        .map_or(f64::NAN, |text| sb_js::number::to_number(&text));
    if parsed.is_finite() && parsed > 0.0 {
        parsed
    } else {
        0.0
    }
}

pub fn text_of(message: Option<&ConversationMessage>) -> JsString {
    let blocks = match message {
        None => return JsString::from(""),
        Some(ConversationMessage::Assistant(message)) => return message.content.clone(),
        Some(ConversationMessage::User(message)) => match &message.content {
            UserContent::Text(text) => return text.clone(),
            UserContent::Blocks(blocks) => blocks,
        },
    };
    let mut joined = JsString::from("");
    for (at, block) in blocks.iter().enumerate() {
        if at > 0 {
            joined.push_str("\n");
        }
        match block {
            MessageContent::Text { text } => joined.push(text),
            MessageContent::ToolResult { content, .. } => joined.push(content),
            MessageContent::Image { .. } | MessageContent::ToolUse { .. } => {}
        }
    }
    joined
}

pub fn tool_result_ids(message: Option<&ConversationMessage>) -> Vec<String> {
    let Some(ConversationMessage::User(message)) = message else {
        return Vec::new();
    };
    let UserContent::Blocks(blocks) = &message.content else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| match block {
            MessageContent::ToolResult { tool_use_id, .. } => Some(
                tool_use_id
                    .as_str()
                    .map(|id| id.to_string_lossy())
                    .unwrap_or_default(),
            ),
            _ => None,
        })
        .collect()
}

pub fn offers(call: &ProviderCall, tool: &str) -> bool {
    call.tools.iter().any(|t| t.name == tool)
}

/// `.slice(0, 160).replace(/\s+/g, " ")`: a cut may leave half of a surrogate pair.
fn head(text: &JsString) -> JsString {
    let cut = text.slice(0, Some(160));
    let mut out = Vec::with_capacity(cut.len());
    let mut in_space = false;
    for &unit in cut.units() {
        let space = char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space);
        if !space {
            out.push(unit);
        } else if !in_space {
            out.push(u16::from(b' '));
        }
        in_space = space;
    }
    JsString::from_units(out)
}

pub fn describe_call(call: &ProviderCall) -> JsString {
    let last = call.messages.last();
    let last_results = tool_result_ids(last);
    let mut out = JsString::from("first message \"");
    out.push(&head(&text_of(call.messages.first())));
    out.push_str(&format!(
        "…\"; {} message(s), last from {}",
        call.messages.len(),
        last.map_or("nobody", ConversationMessage::role)
    ));
    if !last_results.is_empty() {
        out.push_str(&format!(
            " carrying tool results [{}]",
            last_results.join(", ")
        ));
    }
    if call.messages.len() > 1 {
        out.push_str(" reading \"");
        out.push(&head(&text_of(last)));
        out.push_str("…\"");
    }
    out.push_str(&format!("; {} tool(s) offered", call.tools.len()));
    if offers(call, "file_write") {
        out.push_str(" including file_write");
    }
    out
}

/// The problems of a call, as one text; `None` when there is none.
pub fn requires(problems: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let joined = problems
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
    (!joined.is_empty()).then_some(joined)
}

pub fn say(text: &str) -> Reply {
    Reply::Answer(PartialResponse {
        text: Some(JsString::from(text)),
        tool_calls: Some(Vec::new()),
        stop_reason: Some(StopReason::EndTurn),
        usage: None,
    })
}

/// One scripted provider and what it has seen.
pub struct ScriptedRun {
    /// Answers every call, whichever seat took it, and keeps what the tools reported.
    pub provider: Rc<MockAiProvider>,
    /// The steps served so far, in order.
    served: Rc<RefCell<Vec<String>>>,
    /// The call each served step answered, in the same order as `served`.
    calls: Rc<RefCell<Vec<ProviderCall>>>,
    /// Every call that was not the step the script expected.
    violations: Rc<RefCell<Vec<JsString>>>,
    /// Set by a seat just before it hands the call on. The handler runs synchronously at the
    /// start of the call, so it reads its own seat.
    taken_by: Rc<RefCell<Option<String>>>,
}

impl ScriptedRun {
    pub fn served(&self) -> Vec<String> {
        self.served.borrow().clone()
    }

    pub fn calls(&self) -> Vec<ProviderCall> {
        self.calls.borrow().clone()
    }

    pub fn violations(&self) -> Vec<JsString> {
        self.violations.borrow().clone()
    }

    /// A seat of the chain, under the name its provider class gives it: it answers from the
    /// script.
    pub fn seat(self: &Rc<Self>, id: &str, name: &str) -> Rc<ScriptedSeat> {
        Rc::new(ScriptedSeat {
            id: id.to_owned(),
            name: name.to_owned(),
            cell: CapabilityCell::new(self.provider.capabilities()),
            run: self.clone(),
        })
    }
}

/// A seat of the chain: it answers from the script.
pub struct ScriptedSeat {
    id: String,
    name: String,
    cell: CapabilityCell,
    run: Rc<ScriptedRun>,
}

impl HasCapabilityCell for ScriptedSeat {
    fn capability_cell(&self) -> &CapabilityCell {
        &self.cell
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for ScriptedSeat {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.cell
            .read()
            .unwrap_or_else(|_| self.run.provider.capabilities())
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        *self.run.taken_by.borrow_mut() = Some(self.id.clone());
        self.run
            .provider
            .chat(system_prompt, messages, tools, options)
            .await
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for ScriptedSeat {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        *self.run.taken_by.borrow_mut() = Some(self.id.clone());
        self.run
            .provider
            .chat_stream(system_prompt, messages, tools, on_chunk, options)
            .await
    }
}

/// `chain` is PROVIDER_CHAIN's seats, in order. A call made on the provider itself (the
/// provider-registry edge hands it out whole) is taken by the first seat; a seat made by
/// [`scripted_seat`] says which seat it is.
pub fn load_script(script: &[Step], chain: &[String]) -> Rc<ScriptedRun> {
    let provider = Rc::new(MockAiProvider::new(MockProviderConfig {
        name: Some("deepseek".to_owned()),
        streaming: Some(false),
        default_response: None,
    }));
    let served: Rc<RefCell<Vec<String>>> = Rc::default();
    let calls: Rc<RefCell<Vec<ProviderCall>>> = Rc::default();
    let violations: Rc<RefCell<Vec<JsString>>> = Rc::default();
    let taken_by: Rc<RefCell<Option<String>>> = Rc::default();
    // The pause the answer being built owes; the provider awaits it after the handler returns.
    let owed_delay_ms = Rc::new(Cell::new(0.0));
    let owed = owed_delay_ms.clone();
    provider.chat_spy.mock_implementation(move |_| {
        let wait = owed.replace(0.0);
        Box::pin(async move {
            if wait > 0.0 {
                sb_rt::sleep(wait).await;
            }
            Ok(())
        })
    });
    let owed = owed_delay_ms.clone();
    provider.chat_stream_spy.mock_implementation(move |_| {
        let wait = owed.replace(0.0);
        Box::pin(async move {
            if wait > 0.0 {
                sb_rt::sleep(wait).await;
            }
            Ok(())
        })
    });
    let script = script.to_vec();
    let chain = chain.to_vec();
    let (kept_served, kept_calls, kept_violations, kept_taken) = (
        served.clone(),
        calls.clone(),
        violations.clone(),
        taken_by.clone(),
    );
    provider.register_response_handler("golden-script", move |input| {
        let first = chain.first().cloned();
        let seat = kept_taken
            .borrow_mut()
            .take()
            .or_else(|| first.clone())
            .unwrap_or_else(|| "(no seat)".to_owned());
        let call = ProviderCall {
            seat: seat.clone(),
            system_prompt: input.system_prompt.clone(),
            messages: input.messages.to_vec(),
            tools: input.tools.to_vec(),
        };
        let served_so_far = kept_served.borrow().len();
        let index = served_so_far + kept_violations.borrow().len();
        let step = script.get(served_so_far);
        let expected = step.and_then(|s| s.seat.clone()).or(first);
        let problem = match step {
            None => Some("the script has ended".to_owned()),
            Some(_) if Some(&seat) != expected.as_ref() => Some(format!(
                "it reached {seat}, not {}",
                expected.as_deref().unwrap_or("(no seat)")
            )),
            Some(step) => (step.check)(&call),
        };
        match (step, &problem) {
            (Some(step), None) => {
                kept_served.borrow_mut().push(step.step.clone());
                kept_calls.borrow_mut().push(call);
                owed_delay_ms.set(provider_delay_from_env() + step.delay_ms.unwrap_or(0.0));
                let base = MockResponse {
                    text: JsString::from(""),
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: TokenUsage {
                        input_tokens: 100.0,
                        output_tokens: 20.0,
                        total_tokens: 120.0,
                        ..TokenUsage::default()
                    },
                };
                match &step.reply {
                    Reply::Fail(error) => Err(error.clone()),
                    Reply::Answer(partial) => Ok(Some(partial.clone().over(base))),
                }
            }
            _ => {
                let mut violation = JsString::from(format!(
                    "call {index} should be step {served_so_far} \"{}\", but {}. The call, on {seat}: ",
                    step.map_or("(none)", |s| s.step.as_str()),
                    problem.unwrap_or_default(),
                ).as_str());
                violation.push(&describe_call(&call));
                kept_violations.borrow_mut().push(violation.clone());
                let violation = violation.to_string_lossy();
                Err(AppError::new(format!(
                    "golden run: unscripted provider call ({violation})"
                )))
            }
        }
    });
    Rc::new(ScriptedRun {
        provider,
        served,
        calls,
        violations,
        taken_by,
    })
}

// ─── The factory edges ───────────────────────────────────────────────────────

/// One message the channel delivered, in the order it was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivered {
    pub chat_id: String,
    /// `plain` or `markdown`.
    pub format: &'static str,
    pub text: JsString,
}

#[derive(Default)]
struct Edges {
    /// What the provider factory hands out is the script's provider.
    registry: bool,
    seats: Vec<String>,
    run: Option<Rc<ScriptedRun>>,
    channel: Option<Rc<MockChannelAdapter>>,
    delivered: Vec<Delivered>,
}

thread_local! {
    /// What bootstrap was handed. Set per run: the script before boot, the channel by boot.
    static EDGES: RefCell<Edges> = RefCell::default();
}

/// `vi.mock("provider-registry", scriptedProviderRegistry)` of a golden file.
pub fn scripted_provider_registry() {
    EDGES.with_borrow_mut(|edges| edges.registry = true);
}

/// `vi.mock("providers/<id>", scriptedSeat)` of a golden file: one seat's provider class,
/// replaced by a seat of the script. The seat takes the label as its name, as the real class
/// does: health and routing key on that name.
pub fn scripted_seat(id: &str) {
    EDGES.with_borrow_mut(|edges| edges.seats.push(id.to_owned()));
}

/// The channel bootstrap built for this run, if it did.
pub fn channel() -> Option<Rc<MockChannelAdapter>> {
    EDGES.with_borrow(|edges| edges.channel.clone())
}

/// Text and markdown, interleaved as sent: the adapter keeps them in two lists.
pub fn delivered() -> Vec<Delivered> {
    EDGES.with_borrow(|edges| edges.delivered.clone())
}

fn current_run() -> Option<Rc<ScriptedRun>> {
    EDGES.with_borrow(|edges| edges.run.clone())
}

/// Before a boot: this run's script, and nothing left from the run before it.
pub fn reset_edges(run: Rc<ScriptedRun>) {
    let (registry, seats) = EDGES.with_borrow_mut(|edges| {
        edges.run = Some(run.clone());
        edges.channel = None;
        edges.delivered.clear();
        (edges.registry, edges.seats.clone())
    });
    test_edges::reset();
    if registry {
        test_edges::replace_factory(run.provider.clone());
    }
    for id in seats {
        let id_of_seat = id.clone();
        test_edges::replace_seat(
            &id,
            Rc::new(move |label| {
                #[allow(clippy::expect_used)]
                let run = current_run()
                    .expect("golden run: a seat was built before the script was loaded");
                run.seat(&id_of_seat, label) as Rc<dyn test_edges::Seat>
            }),
        );
    }
    sb_app::core::test_edges::reset();
    sb_app::core::test_edges::no_framework_vault_targets();
    sb_app::core::test_edges::replace_channel(Rc::new(scripted_channel));
}

/// `initializeChannel` of a golden run: a mock channel that also lists what it delivers.
fn scripted_channel() -> Rc<dyn sb_channels::channels::hub::hub_channel::HubMember> {
    let channel = Rc::new(MockChannelAdapter::new(MockChannelConfig {
        channel_type: sb_contracts::channels::channel_messages_interface::ChannelType::Cli,
        name: "golden-run".to_owned(),
        supports_streaming: None,
        supports_rich_messaging: None,
        supports_interactivity: None,
        auto_confirm: None,
    }));
    EDGES.with_borrow_mut(|edges| edges.channel = Some(channel.clone()));
    Rc::new(GoldenChannel(channel))
}

fn deliver(chat_id: &str, format: &'static str, text: &JsString) {
    EDGES.with_borrow_mut(|edges| {
        edges.delivered.push(Delivered {
            chat_id: chat_id.to_owned(),
            format,
            text: text.clone(),
        });
    });
}

struct GoldenChannel(Rc<MockChannelAdapter>);

#[async_trait::async_trait(?Send)]
impl IChannelCore for GoldenChannel {
    fn name(&self) -> String {
        self.0.name.clone()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.0.connect().await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.0.disconnect().await
    }

    fn is_healthy(&self) -> bool {
        self.0.is_healthy()
    }
}

impl IChannelReceiver for GoldenChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.0.on_message(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for GoldenChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        deliver(chat_id, "plain", text);
        self.0.send_text(chat_id, text).await
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        deliver(chat_id, "markdown", markdown);
        self.0.send_markdown(chat_id, markdown, options).await
    }
}

impl Channel for GoldenChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        self.0.streaming()
    }

    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        self.0.rich_messaging()
    }

    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.0.interactive()
    }
}

impl IChannelAdapter for GoldenChannel {}

impl sb_channels::channels::hub::hub_channel::HubMember for GoldenChannel {}
