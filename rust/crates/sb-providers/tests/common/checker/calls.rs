//! The call log, a bare provider's outcome, and who answered.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, ResponseMeta,
    StopReason, TokenUsage, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_providers::agents::orchestrator_runtime_utils::{
    is_empty_provider_response, record_bare_provider_outcome,
};
use sb_providers::agents::providers::provider_call_log::*;
use sb_replay::to_number;
use sb_rt::{date_now, sleep};

use super::values::*;

fn served_of(v: &Value) -> ProviderServedBy {
    ProviderServedBy {
        provider: text(v, "provider"),
        model: opt(v, "model"),
    }
}

fn response_of(v: &Value) -> ProviderResponse {
    let call = |c: &Value| ToolCall {
        id: text(c, "id").into(),
        name: text(c, "name").into(),
        input: Object::new().into(),
        provider_metadata: None,
    };
    let usage = |u: &Value| TokenUsage {
        input_tokens: num(u, "inputTokens").unwrap(),
        output_tokens: num(u, "outputTokens").unwrap(),
        total_tokens: num(u, "totalTokens").unwrap(),
        cache_read_input_tokens: num(u, "cacheReadInputTokens"),
        cache_read_field: opt(u, "cacheReadField"),
        ..TokenUsage::default()
    };
    ProviderResponse {
        text: js(v, "text"),
        tool_calls: list(v, "toolCalls").iter().map(call).collect(),
        stop_reason: StopReason::parse(&text(v, "stopReason")).unwrap(),
        usage: v.get("usage").map(usage),
        served_by: v.get("servedBy").map(served_of),
        meta: v.get("meta").map(|m| ResponseMeta {
            empty: flag(m, "empty"),
            reason: None,
        }),
        auxiliary_usage: None,
    }
}

/// `-0` and the like, which a fixture writes as an object.
fn decoded(v: &Value) -> Value {
    match v.get("$js") {
        Some(_) => Value::Number(to_number(v)),
        None => v.clone(),
    }
}

pub fn call_line(input: &Value) -> Value {
    let request = input.get("request").unwrap();
    let (prompt, context) = (js(request, "systemPrompt"), js(request, "turnContext"));
    let content = |m: &Value| m.get("content").cloned().unwrap_or(Value::Undefined);
    let messages = request
        .get("messages")
        .map(|_| -> Vec<Value> { list(request, "messages").iter().map(content).collect() });
    let fields = turn_request_fields(TurnRequest {
        system_prompt: request.get("systemPrompt").map(|_| &prompt),
        messages: messages.as_deref(),
        tools: request.get("tools").map(|_| list(request, "tools")),
        turn_context: request.get("turnContext").map(|_| &context),
    });
    let mut extra = sb_log::Meta::new();
    if input.get("extra").is_some() {
        extra = fields.clone();
        for (key, value) in pairs(input, "extra") {
            extra.insert(key, value);
        }
    }
    let outcome = input.get("outcome").unwrap();
    let response = outcome.get("response").map(response_of);
    let thrown = match (outcome.get("error"), outcome.get("value")) {
        (Some(fault), _) => Some(Thrown::Error(error_of(fault))),
        (_, value) => value.map(|v| Thrown::Value(decoded(v))),
    };
    let outcome = match (&response, &thrown) {
        (Some(response), _) => ProviderCallOutcome::Response(response),
        (_, Some(thrown)) => ProviderCallOutcome::Error(thrown),
        _ => ProviderCallOutcome::Neither,
    };
    let started_at = date_now() - num(input, "ago").unwrap();
    log_provider_call(
        &text(input, "label"),
        &text(input, "provider"),
        started_at,
        &outcome,
        extra,
    )
    .unwrap();
    let fields: Object = fields
        .iter()
        .map(|(k, v)| match v {
            sb_log::MetaValue::Data(v) => (k.clone(), v.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    obj([
        ("fields", Value::Object(fields)),
        ("median", or_null(median_turn_ms())),
        ("logs", log_lines()),
    ])
}

struct Bare(bool);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Bare {
    fn name(&self) -> String {
        "Kimi (Moonshot)".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("never asked"))
    }

    fn provider_count(&self) -> Option<usize> {
        self.0.then_some(1)
    }
}

pub async fn outcomes(input: &Value) -> Value {
    let health = new_health();
    let mut empty = Vec::new();
    for step in list(input, "steps") {
        let advance = num(step, "advance").unwrap();
        if advance > 0.0 {
            sleep(advance).await;
        }
        let response = step.get("response").map(response_of);
        let error = step.get("error").map(error_of);
        let outcome = response.as_ref().ok_or_else(|| error.as_ref().unwrap());
        let provider = Bare(flag(step, "chain") == Some(true));
        record_bare_provider_outcome(&health, &provider, outcome, flag(step, "single").unwrap());
        empty.push(or_null(response.as_ref().map(is_empty_provider_response)));
    }
    obj([
        ("empty", Value::Array(empty)),
        ("health", entries(&health)),
        ("episodes", health.get_down_episodes("kimi").into()),
        ("logs", log_lines()),
    ])
}

pub fn served(input: &Value) -> Value {
    let by = input.get("served").map(served_of);
    let model_id = opt(input, "modelId");
    let (provider, model) = resolve_served_identity(
        &text(input, "providerName"),
        model_id.as_deref(),
        by.as_ref(),
    );
    served_json(&ProviderServedBy { provider, model })
}
