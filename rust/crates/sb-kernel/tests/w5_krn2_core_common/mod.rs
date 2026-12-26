//! Stand-ins shared by the ported gateway and consensus tests.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_js::JsString;

/// What one `chat` call received.
pub struct Call {
    pub system_prompt: String,
    /// The text of the one user message.
    pub content: String,
    pub tools: usize,
}

pub struct Mock {
    pub name: &'static str,
    pub model: Option<&'static str>,
    pub streaming: bool,
    /// Whether it has `chatStream`.
    pub has_stream: bool,
    pub answers: RefCell<VecDeque<Result<ProviderResponse, AppError>>>,
    pub calls: RefCell<Vec<Call>>,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            name: "mock",
            model: Some("mock-model"),
            streaming: true,
            has_stream: true,
            answers: RefCell::default(),
            calls: RefCell::default(),
        }
    }
}

/// A reviewer that gives these answers, one per call.
pub fn reviewer(answers: Vec<Result<ProviderResponse, AppError>>) -> Rc<Mock> {
    Rc::new(Mock {
        name: "groq",
        answers: RefCell::new(answers.into()),
        ..Mock::default()
    })
}

pub fn response(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::parse("end_turn").unwrap(),
        usage: None,
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

pub fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        cache_read_field: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Mock {
    fn name(&self) -> String {
        self.name.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.streaming,
            ..Default::default()
        }
    }

    fn model(&self) -> Option<String> {
        self.model.map(str::to_owned)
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
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let content = match messages.first() {
            Some(ConversationMessage::User(user)) => match &user.content {
                UserContent::Text(content) => content.to_string_lossy(),
                _ => panic!("text only"),
            },
            _ => panic!("user only"),
        };
        self.calls.borrow_mut().push(Call {
            system_prompt: system_prompt.to_string_lossy(),
            content,
            tools: tools.len(),
        });
        self.answers.borrow_mut().pop_front().unwrap()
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
        panic!("chat_stream must not be called")
    }
}
