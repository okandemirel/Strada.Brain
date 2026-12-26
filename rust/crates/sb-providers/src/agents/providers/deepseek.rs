//! `agents/providers/deepseek.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ProviderCapabilities, ProviderResponse,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, MetaValue, get_logger};

use super::jsv::{self, opt, prop};
use super::openai::{
    Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, assistant_tool_call_message, choice_of,
    features, openai_stop_reason, reasoning_block, reply_usage, response,
    retained_reasoning_content, strip_reasoning_blocks, tool_call_list, tool_call_of,
};

struct DeepSeekDialect;

impl Dialect for DeepSeekDialect {
    fn parse_response(&self, _name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        let (choice, message) = choice_of("DeepSeek", data)?;
        let reasoning = prop(message, "reasoning_content")?;
        let content = jsv::text_or(opt(message, "content"), "");
        // R1's chain of thought goes before the answer.
        let text = match reasoning.filter(|r| jsv::truthy(Some(r))) {
            Some(reasoning) => {
                let mut text = reasoning_block(&jsv::text_of(reasoning));
                text.push(&content);
                text
            }
            None => content,
        };
        let tool_calls = tool_call_list(message)?
            .iter()
            .map(|tc| tool_call_of(tc, None))
            .collect::<Result<Vec<_>, _>>()?;
        let stop_reason =
            openai_stop_reason(opt(Some(choice), "finish_reason").and_then(Value::as_str));

        let usage = opt(Some(data), "usage");
        if let Some(hit) =
            opt(usage, "prompt_cache_hit_tokens").filter(|hit| jsv::truthy(Some(hit)))
        {
            let mut meta = Meta::new();
            meta.insert("cacheHit", MetaValue::Data(hit.clone()));
            let miss = jsv::present(opt(usage, "prompt_cache_miss_tokens"))
                .cloned()
                .unwrap_or(Value::Number(0.0));
            meta.insert("cacheMiss", MetaValue::Data(miss));
            if let Some(reasoning) =
                opt(opt(usage, "completion_tokens_details"), "reasoning_tokens")
            {
                meta.insert("reasoningTokens", MetaValue::Data(reasoning.clone()));
            }
            get_logger()
                .map_err(|e| AppError::new(e.to_string()))?
                .debug("DeepSeek cache stats", Some(meta))
                .map_err(jsv::js_error)?;
        }
        Ok(response(
            text,
            tool_calls,
            stop_reason,
            reply_usage(data, true),
        ))
    }

    /// Old chain of thought is not replayed as visible assistant text.
    fn adapt_messages(&self, messages: &mut Vec<Value>) -> Result<(), AppError> {
        strip_reasoning_blocks(messages);
        Ok(())
    }

    /// Thinking mode rejects a replayed tool-call message without its reasoning.
    fn assistant_tool_call_message(&self, msg: &AssistantMessage, model: &str) -> Object {
        let mut built = assistant_tool_call_message(msg, |_, _| {});
        let placeholder = || {
            sb_js::to_lower_case(model)
                .contains("reasoner")
                .then(|| JsString::from("(reasoning not retained)"))
        };
        if let Some(reasoning) = retained_reasoning_content(msg).or_else(placeholder) {
            built.insert("reasoning_content", reasoning);
        }
        built
    }
}

/// `new DeepSeekDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "DeepSeek".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens: 8192.0,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: false,
                system_prompt: true,
                context_window: Some(128_000.0),
                thinking_supported: Some(true),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["reasoning", "context_caching"])),
            }),
            dialect: Box::new(DeepSeekDialect),
            raw_effort: None,
        },
        deps,
    )
}
