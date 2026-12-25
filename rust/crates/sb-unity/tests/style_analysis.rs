//! `agents/style/style-analysis.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_js::JsString;
use sb_unity::agents::style::style_analysis::{Analysis, Source, StyleAnalysis};

#[derive(Default)]
struct Stub {
    reply: String,
    streaming: bool,
    chats: Cell<u32>,
    streams: Cell<u32>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Stub {
    fn name(&self) -> String {
        "stub".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: self.streaming,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.chats.set(self.chats.get() + 1);
        Ok(ProviderResponse {
            text: JsString::from(self.reply.as_str()),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Stub {
    async fn chat_stream(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StreamCallback,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.streams.set(self.streams.get() + 1);
        Err(AppError::new(
            "chatStream() must not be called with streaming disabled",
        ))
    }
}

fn replying(reply: String) -> Rc<Stub> {
    Rc::new(Stub {
        reply,
        ..Stub::default()
    })
}

fn profile(family: &str, shading: &str) -> String {
    let pipeline = if family == "pixel" {
        "sprite-native"
    } else {
        "realtime-3d"
    };
    format!(
        r##"{{"family":"{family}","pipeline":"{pipeline}","palette":["#334455"],"shading":"{shading}"}}"##
    )
}

/// Names no family keyword, so the keyword fallback cannot land on either answer by accident.
const GDD: &str = "A quiet game about tending a lighthouse. The art should feel grounded.";

fn analyze(provider: Rc<Stub>, streaming_enabled: Option<bool>) -> Analysis {
    let analysis = StyleAnalysis::new(Some(provider), streaming_enabled);
    sb_rt::run(async move { analysis.analyze(&JsString::from(GDD)).await })
        .unwrap()
        .unwrap()
}

#[test]
fn ignores_a_draft_object_inside_a_closed_reasoning_block() {
    let reply = format!(
        "<reasoning>First draft: {} — no, the doc says grounded.</reasoning>\n{}",
        profile("pixel", "flat"),
        profile("realistic", "pbr-realistic")
    );
    let found = analyze(replying(reply), None);
    assert_eq!(found.source, Source::Llm);
    assert_eq!(found.profile.family, "realistic");
    assert_eq!(found.profile.shading, "pbr-realistic");
}

#[test]
fn takes_no_object_from_a_reply_that_never_left_its_reasoning_block() {
    let reply = format!(
        "<reasoning>Maybe {} fits, let me check the palette",
        profile("pixel", "flat")
    );
    assert_eq!(
        analyze(replying(reply), None).source,
        Source::KeywordFallback
    );
}

#[test]
fn with_streaming_disabled_analyzes_through_chat() {
    let provider = Rc::new(Stub {
        reply: profile("realistic", "pbr-realistic"),
        streaming: true,
        ..Stub::default()
    });
    let found = analyze(provider.clone(), Some(false));
    assert_eq!(found.source, Source::Llm);
    assert_eq!(provider.chats.get(), 1);
    assert_eq!(provider.streams.get(), 0);
}

#[test]
fn removes_thinking_once_and_reads_what_that_leaves() {
    // Taking the inner block out puts a new pair of tags together; the text between them stays.
    let reply = format!(
        "Answer: <rea<think></think>soning>{}</reasoning>{}",
        profile("realistic", "pbr-realistic"),
        profile("pixel", "flat")
    );
    let found = analyze(replying(reply), None);
    assert_eq!(found.source, Source::Llm);
    assert_eq!(found.profile.family, "realistic");
}
