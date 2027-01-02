//! `tests/helpers/mock-provider.ts`: a provider that answers from a script and keeps every
//! interaction.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    StreamCallback, TokenUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{date_now, sleep, start};

use crate::error::TestkitError;
use crate::spy::{Promised, Spy};

#[derive(Clone, Debug, PartialEq)]
pub struct MockResponse {
    pub text: JsString,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: StopReason,
    pub usage: TokenUsage,
}

/// `Partial<MockResponse>`: `None` is an absent member.
#[derive(Clone, Debug, Default)]
pub struct PartialResponse {
    pub text: Option<JsString>,
    pub tool_calls: Option<Vec<ToolCall>>,
    pub stop_reason: Option<StopReason>,
    pub usage: Option<TokenUsage>,
}

impl PartialResponse {
    pub fn text(text: impl Into<JsString>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// `{ ...base, ...self }`.
    pub fn over(self, base: MockResponse) -> MockResponse {
        MockResponse {
            text: self.text.unwrap_or(base.text),
            tool_calls: self.tool_calls.unwrap_or(base.tool_calls),
            stop_reason: self.stop_reason.unwrap_or(base.stop_reason),
            usage: self.usage.unwrap_or(base.usage),
        }
    }
}

pub(crate) fn usage(input_tokens: f64, output_tokens: f64) -> TokenUsage {
    TokenUsage {
        input_tokens,
        output_tokens,
        total_tokens: input_tokens + output_tokens,
        ..TokenUsage::default()
    }
}

fn response(
    text: &str,
    tool_calls: Vec<ToolCall>,
    stop_reason: StopReason,
    input: f64,
    output: f64,
) -> MockResponse {
    MockResponse {
        text: text.into(),
        tool_calls,
        stop_reason,
        usage: usage(input, output),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderInteraction {
    pub system_prompt: JsString,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<ToolDefinition>,
    pub response: MockResponse,
    /// Epoch milliseconds of the `Date`.
    pub timestamp: f64,
}

/// A tool result the engine reported back: evidence that a tool ran.
#[derive(Clone, Debug, PartialEq)]
pub struct CapturedToolResult {
    pub tool_call_id: Value,
    pub name: String,
    pub content: JsString,
    pub is_error: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MockProviderConfig {
    pub name: Option<String>,
    pub streaming: Option<bool>,
    pub default_response: Option<PartialResponse>,
}

/// What a response handler is given.
pub struct HandlerInput<'a> {
    pub system_prompt: &'a JsString,
    pub messages: &'a [ConversationMessage],
    pub tools: &'a [ToolDefinition],
}

/// `Ok(None)` is `undefined`; an `Err` is a throw.
pub type ResponseHandler = Rc<dyn Fn(HandlerInput<'_>) -> Result<Option<MockResponse>, AppError>>;

/// The arguments of `chatSpy` (and of `chatStreamSpy`, less the callback).
pub type ChatArgs = (JsString, Vec<ConversationMessage>, Vec<ToolDefinition>);

/// The arguments of `chatStreamSpy`.
pub type ChatStreamArgs = (
    JsString,
    Vec<ConversationMessage>,
    Vec<ToolDefinition>,
    StreamCallback,
);

/// `MockAIProvider`.
pub struct MockAiProvider {
    pub name: String,
    pub capabilities: ProviderCapabilities,
    response_queue: RefCell<VecDeque<MockResponse>>,
    default_response: RefCell<MockResponse>,
    /// In the order of the original's `Map`.
    response_handlers: RefCell<Vec<(String, ResponseHandler)>>,
    /// How often the handlers were cleared.
    clears: Cell<u32>,
    interactions: RefCell<Vec<ProviderInteraction>>,
    pub chat_spy: Spy<ChatArgs, Promised<Result<(), AppError>>>,
    pub chat_stream_spy: Spy<ChatStreamArgs, Promised<Result<(), AppError>>>,
}

impl MockAiProvider {
    pub fn new(config: MockProviderConfig) -> Self {
        let default_response = response(
            "This is a mock response",
            Vec::new(),
            StopReason::EndTurn,
            100.0,
            50.0,
        );
        Self {
            name: config.name.unwrap_or_else(|| "mock-provider".to_owned()),
            capabilities: ProviderCapabilities {
                max_tokens: 4096.0,
                streaming: config.streaming.unwrap_or(true),
                structured_streaming: false,
                tool_calling: true,
                vision: false,
                system_prompt: true,
                ..ProviderCapabilities::default()
            },
            response_queue: RefCell::default(),
            default_response: RefCell::new(
                config
                    .default_response
                    .unwrap_or_default()
                    .over(default_response),
            ),
            response_handlers: RefCell::default(),
            clears: Cell::new(0),
            interactions: RefCell::default(),
            chat_spy: Spy::resolving(Ok(())),
            chat_stream_spy: Spy::resolving(Ok(())),
        }
    }

    pub fn queue_response(&self, partial: PartialResponse) {
        let base = response("", Vec::new(), StopReason::EndTurn, 100.0, 50.0);
        self.response_queue
            .borrow_mut()
            .push_back(partial.over(base));
    }

    pub fn queue_responses(&self, responses: impl IntoIterator<Item = PartialResponse>) {
        for partial in responses {
            self.queue_response(partial);
        }
    }

    pub fn set_default_response(&self, partial: PartialResponse) {
        let merged = partial.over(self.default_response.borrow().clone());
        *self.default_response.borrow_mut() = merged;
    }

    pub fn register_response_handler(
        &self,
        name: &str,
        handler: impl Fn(HandlerInput<'_>) -> Result<Option<MockResponse>, AppError> + 'static,
    ) {
        let handler: ResponseHandler = Rc::new(handler);
        let mut handlers = self.response_handlers.borrow_mut();
        match handlers.iter_mut().find(|(own, _)| own == name) {
            Some(entry) => entry.1 = handler,
            None => handlers.push((name.to_owned(), handler)),
        }
    }

    fn queue_scripted(
        &self,
        text: &str,
        tool_calls: Vec<ToolCall>,
        stop_reason: StopReason,
        input: f64,
        output: f64,
    ) {
        self.response_queue.borrow_mut().push_back(response(
            text,
            tool_calls,
            stop_reason,
            input,
            output,
        ));
    }

    fn queue_plan(&self) {
        // The engine's first call is the planning turn.
        self.queue_scripted(
            "Plan: run the requested tools, then answer.",
            Vec::new(),
            StopReason::EndTurn,
            80.0,
            30.0,
        );
    }

    /// `intermediate_text` is `None` for the parameter's default.
    pub fn simulate_tool_call_flow(
        &self,
        tool_calls: Vec<ToolCall>,
        final_response_text: &str,
        intermediate_text: Option<&str>,
    ) {
        self.queue_plan();
        self.queue_scripted(
            intermediate_text.unwrap_or("I'll help you with that..."),
            tool_calls,
            StopReason::ToolUse,
            200.0,
            100.0,
        );
        self.queue_scripted(
            final_response_text,
            Vec::new(),
            StopReason::EndTurn,
            300.0,
            150.0,
        );
    }

    pub fn simulate_error_recovery_flow(
        &self,
        first_tool_call: ToolCall,
        second_tool_call: ToolCall,
        final_response_text: &str,
    ) {
        self.queue_plan();
        self.queue_scripted(
            "Let me try that...",
            vec![first_tool_call],
            StopReason::ToolUse,
            200.0,
            100.0,
        );
        self.queue_scripted(
            "I see the error, let me fix it...",
            vec![second_tool_call],
            StopReason::ToolUse,
            300.0,
            120.0,
        );
        self.queue_scripted(
            final_response_text,
            Vec::new(),
            StopReason::EndTurn,
            350.0,
            150.0,
        );
    }

    /// Each sequence is `(toolCalls, responseText)`.
    pub fn simulate_multi_tool_sequence(
        &self,
        sequences: Vec<(Vec<ToolCall>, String)>,
        final_response_text: &str,
    ) {
        for (tool_calls, text) in sequences {
            self.queue_scripted(&text, tool_calls, StopReason::ToolUse, 200.0, 100.0);
        }
        self.queue_scripted(
            final_response_text,
            Vec::new(),
            StopReason::EndTurn,
            400.0,
            200.0,
        );
    }

    /// The first answer a handler gives, in registration order.
    fn handled(&self, input: &ChatArgs) -> Result<Option<MockResponse>, AppError> {
        let mut at = 0;
        loop {
            let handler = self
                .response_handlers
                .borrow()
                .get(at)
                .map(|(_, handler)| handler.clone());
            let Some(handler) = handler else {
                return Ok(None);
            };
            let clears = self.clears.get();
            let found = handler(HandlerInput {
                system_prompt: &input.0,
                messages: &input.1,
                tools: &input.2,
            })?;
            if found.is_some() {
                return Ok(found);
            }
            // An iterator over a `Map` that was cleared starts over.
            at = if self.clears.get() == clears {
                at + 1
            } else {
                0
            };
        }
    }

    fn next_response(&self) -> MockResponse {
        let queued = self.response_queue.borrow_mut().pop_front();
        queued.unwrap_or_else(|| self.default_response.borrow().clone())
    }

    fn record_interaction(&self, input: &ChatArgs, response: &MockResponse) {
        self.interactions.borrow_mut().push(ProviderInteraction {
            system_prompt: input.0.clone(),
            messages: input.1.clone(),
            tools: input.2.clone(),
            response: response.clone(),
            timestamp: date_now(),
        });
    }

    pub fn interactions(&self) -> Vec<ProviderInteraction> {
        self.interactions.borrow().clone()
    }

    /// Empties the interactions, the queue and the handlers. The spies and the default stay.
    pub fn clear(&self) {
        self.interactions.borrow_mut().clear();
        self.response_queue.borrow_mut().clear();
        self.response_handlers.borrow_mut().clear();
        self.clears.set(self.clears.get() + 1);
    }

    pub fn get_tool_call_interactions(&self) -> Vec<ProviderInteraction> {
        self.interactions
            .borrow()
            .iter()
            .filter(|i| !i.response.tool_calls.is_empty())
            .cloned()
            .collect()
    }

    pub fn assert_tool_called(&self, tool_name: &str) -> Result<(), TestkitError> {
        let names: Vec<String> = self
            .get_all_tool_calls()
            .into_iter()
            .map(|call| call.name.to_string())
            .collect();
        if names.iter().any(|name| name == tool_name) {
            return Ok(());
        }
        let joined = names.join(", ");
        Err(TestkitError::ToolNotCalled {
            tool: tool_name.to_owned(),
            called: if joined.is_empty() {
                "none".to_owned()
            } else {
                joined
            },
        })
    }

    /// The calls the mock asked for, which is not evidence that anything ran.
    pub fn get_all_tool_calls(&self) -> Vec<ToolCall> {
        self.interactions
            .borrow()
            .iter()
            .flat_map(|i| i.response.tool_calls.iter().cloned())
            .collect()
    }

    /// The results the engine fed back, once each, oldest first.
    pub fn get_tool_results(&self) -> Vec<CapturedToolResult> {
        let calls = self.get_all_tool_calls();
        let mut results: Vec<CapturedToolResult> = Vec::new();
        for interaction in self.interactions.borrow().iter() {
            for message in &interaction.messages {
                let ConversationMessage::User(user) = message else {
                    continue;
                };
                let UserContent::Blocks(blocks) = &user.content else {
                    continue;
                };
                for block in blocks {
                    let MessageContent::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } = block
                    else {
                        continue;
                    };
                    if results.iter().any(|r| r.tool_call_id == *tool_use_id) {
                        continue;
                    }
                    results.push(CapturedToolResult {
                        tool_call_id: tool_use_id.clone(),
                        // A later call of the same id renames it, as `Map.set` does.
                        name: calls
                            .iter()
                            .rev()
                            .find(|call| call.id == *tool_use_id)
                            .map_or_else(
                                || "<unrequested>".to_owned(),
                                |call| call.name.to_string(),
                            ),
                        content: content.clone(),
                        is_error: *is_error == Some(true),
                    });
                }
            }
        }
        results
    }

    /// The result of the last execution of one tool.
    pub fn get_tool_result(&self, tool_name: &str) -> Option<CapturedToolResult> {
        self.get_tool_results()
            .into_iter()
            .rfind(|r| r.name == tool_name)
    }
}

fn to_provider_response(mock: MockResponse) -> ProviderResponse {
    ProviderResponse {
        text: mock.text,
        tool_calls: mock.tool_calls,
        stop_reason: mock.stop_reason,
        usage: Some(mock.usage),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for MockAiProvider {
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
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let args = (system_prompt.clone(), messages, tools);
        let response = match self.handled(&args)? {
            Some(handled) => handled,
            None => self.next_response(),
        };
        self.record_interaction(&args, &response);
        start(self.chat_spy.call(args)).await?;
        Ok(to_provider_response(response))
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for MockAiProvider {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let args = (system_prompt.clone(), messages, tools);
        let response = match self.handled(&args)? {
            Some(handled) => handled,
            None => self.next_response(),
        };
        // One chunk a word, a millisecond apart.
        if !response.text.is_empty() {
            for word in response.text.units().split(|unit| *unit == u16::from(b' ')) {
                let mut chunk = JsString::from_units(word.to_vec());
                chunk.push_str(" ");
                on_chunk(chunk);
                sleep(1.0).await;
            }
        }
        self.record_interaction(&args, &response);
        start(
            self.chat_stream_spy
                .call((args.0, args.1, args.2, on_chunk)),
        )
        .await?;
        Ok(to_provider_response(response))
    }
}

/// `createMockProvider(config)`.
pub fn create_mock_provider(config: MockProviderConfig) -> Rc<MockAiProvider> {
    Rc::new(MockAiProvider::new(config))
}

/// `createMockToolCall`.
pub fn create_mock_tool_call(id: &str, name: &str, input: Object) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned().into(),
        input: Value::Object(input),
        provider_metadata: None,
    }
}
