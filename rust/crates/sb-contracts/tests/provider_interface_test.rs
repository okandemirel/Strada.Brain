//! `src/agents/providers/provider.interface.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_js::JsString;
use sb_rt::{AbortController, start};

type ChatArgs = (
    JsString,
    Vec<ConversationMessage>,
    Vec<ToolDefinition>,
    Option<ProviderCallOptions>,
);

#[derive(Default)]
struct Stub {
    chats: RefCell<Vec<ChatArgs>>,
    streams: Cell<usize>,
}

fn response() -> ProviderResponse {
    ProviderResponse {
        text: "answer".into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            total_tokens: 2.0,
            ..Default::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Stub {
    fn name(&self) -> String {
        "stub".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: true,
            system_prompt: true,
            ..Default::default()
        }
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats
            .borrow_mut()
            .push((system_prompt.clone(), messages, tools, options));
        Ok(response())
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Stub {
    async fn chat_stream(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: StreamCallback,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.streams.set(self.streams.get() + 1);
        Ok(response())
    }
}

#[test]
fn streams_when_the_provider_can_and_nothing_turned_streaming_off() {
    let stub = Rc::new(Stub::default());
    let provider: Rc<dyn IAIProvider> = stub.clone();
    sb_rt::run(async move {
        for mode in [
            None,
            Some(StreamOrChatMode {
                streaming: Some(true),
            }),
        ] {
            let call = stream_or_chat_text(provider.clone(), "sys".into(), "hi".into(), None, mode);
            start(call).await.unwrap();
        }
    })
    .unwrap();
    assert_eq!(stub.streams.get(), 2);
    assert!(stub.chats.borrow().is_empty());
}

#[test]
fn calls_chat_never_chat_stream_when_streaming_is_off_with_the_callers_options() {
    let stub = Rc::new(Stub::default());
    let provider: Rc<dyn IAIProvider> = stub.clone();
    let signal = AbortController::new().signal().clone();
    let options = ProviderCallOptions {
        max_tokens: Some(123.0),
        signal: Some(signal),
        ..Default::default()
    };
    let response = sb_rt::run(async move {
        let mode = StreamOrChatMode {
            streaming: Some(false),
        };
        start(stream_or_chat_text(
            provider,
            "sys".into(),
            "hi".into(),
            Some(options),
            Some(mode),
        ))
        .await
    })
    .unwrap()
    .unwrap();
    assert_eq!(response.text, "answer");
    assert_eq!(stub.streams.get(), 0);
    let chats = stub.chats.borrow();
    let (system, messages, tools, options) = chats.first().unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(*system, "sys");
    assert_eq!(
        messages,
        &[ConversationMessage::User(UserMessage {
            content: UserContent::Text("hi".into())
        })]
    );
    assert!(tools.is_empty());
    let options = options.as_ref().unwrap();
    assert_eq!(options.max_tokens, Some(123.0));
    assert!(options.signal.is_some());
}

#[test]
fn hands_the_provider_a_system_prompt_cut_inside_a_surrogate_pair() {
    let stub = Rc::new(Stub::default());
    let provider: Rc<dyn IAIProvider> = stub.clone();
    let prompt = JsString::from("sys😀").slice(0, Some(4));
    let given = prompt.clone();
    sb_rt::run(async move {
        let mode = StreamOrChatMode {
            streaming: Some(false),
        };
        start(stream_or_chat_text(
            provider,
            given,
            "hi".into(),
            None,
            Some(mode),
        ))
        .await
        .unwrap();
    })
    .unwrap();
    assert_eq!(stub.chats.borrow().first().unwrap().0, prompt);
}
