//! One call to the reviewer: its deadline, its health record and its spend.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ConsensusUsageEntry;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, ResponseSchema,
};
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_providers::agents::orchestrator_runtime_utils::record_bare_provider_outcome;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::{AbortController, AbortReason, Task, race, set_timeout, start, yield_now};
use sb_values::agents::orchestrator_runtime_utils::holds_no_answer;

/// Every reviewer call lands here as it completes, so a failure after the first still reports
/// what that call spent.
pub(in crate::agent_core::routing) type Spent = Rc<RefCell<Vec<ConsensusUsageEntry>>>;

/// Consensus runs only beside another provider, so the reviewer's seat is never the only one.
const IS_SINGLE_PROVIDER: bool = false;

/// What a call threw. The deadline is the caller's budget, not a measure of the seat, so it is
/// told apart and leaves the health record alone.
#[derive(Clone)]
enum Failure {
    Deadline(AppError),
    Seat(AppError),
}

#[derive(Clone)]
pub(in crate::agent_core::routing) struct Reviewer {
    pub health: ProviderHealthRegistry,
    pub review_timeout_ms: f64,
}

impl Reviewer {
    pub(super) async fn chat_with_timeout(
        self,
        provider: Rc<dyn IAIProvider>,
        system_prompt: JsString,
        content: JsString,
        response_schema: Option<ResponseSchema>,
        spent: Spent,
    ) -> Result<ProviderResponse, AppError> {
        let raw = start(chat_with_timeout_raw(
            self.review_timeout_ms,
            provider.clone(),
            system_prompt,
            content,
            response_schema,
        ))
        .await;
        let response = match raw {
            Ok(response) => response,
            // The deadline's own error carries no spend.
            Err(Failure::Deadline(error)) => return Err(error),
            Err(Failure::Seat(error)) => {
                spend_of_failure(&error, provider.as_ref(), &spent);
                // The reviewer is built bare: unrecorded, a dead seat stayed available.
                record_bare_provider_outcome(
                    &self.health,
                    provider.as_ref(),
                    Err(&error),
                    IS_SINGLE_PROVIDER,
                );
                return Err(error);
            }
        };
        record_bare_provider_outcome(
            &self.health,
            provider.as_ref(),
            Ok(&response),
            IS_SINGLE_PROVIDER,
        );
        if let Some(entry) = usage_entry_of(&response, provider.name()) {
            spent.borrow_mut().push(entry);
        }
        // An empty reply reviewed nothing.
        if holds_no_answer(Some(&response.text), response.tool_calls.len()) {
            return Err(AppError::new(format!(
                "Consensus reviewer \"{}\" returned an empty response (no text or tool calls)",
                provider.name()
            )));
        }
        Ok(response)
    }
}

/// A chain that failed after spending hangs the spend on the error.
fn spend_of_failure(error: &AppError, provider: &dyn IAIProvider, spent: &Spent) {
    let usage = error.spend.as_ref().and_then(|spend| spend.usage.as_ref());
    if let Some(usage) = usage
        && (usage.input_tokens > 0.0 || usage.output_tokens > 0.0)
    {
        spent.borrow_mut().push(ConsensusUsageEntry {
            provider: Some(provider.name()),
            model: None,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
        });
    }
}

/// One reviewer call's spend: its own usage plus any superseded attempt the chain carried.
fn usage_entry_of(
    response: &ProviderResponse,
    fallback_provider: String,
) -> Option<ConsensusUsageEntry> {
    let parts: Vec<_> = [&response.usage, &response.auxiliary_usage]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        return None;
    }
    // `undefined` for no part, else the sum counted from 0.
    let total =
        |values: Vec<f64>| (!values.is_empty()).then(|| values.into_iter().fold(0.0, |a, b| a + b));
    let served = response.served_by.as_ref();
    Some(ConsensusUsageEntry {
        provider: Some(served.map_or(fallback_provider, |by| by.provider.clone())),
        model: served.and_then(|by| by.model.clone()),
        input_tokens: total(parts.iter().map(|u| u.input_tokens).collect()).unwrap_or(0.0),
        output_tokens: total(parts.iter().map(|u| u.output_tokens).collect()).unwrap_or(0.0),
        cache_creation_input_tokens: total(
            parts
                .iter()
                .filter_map(|u| u.cache_creation_input_tokens)
                .collect(),
        ),
        cache_read_input_tokens: total(
            parts
                .iter()
                .filter_map(|u| u.cache_read_input_tokens)
                .collect(),
        ),
    })
}

/// `response_schema` is passed per call: the re-execution runs the user's own request and must
/// not be made to answer with a verdict object.
async fn chat_with_timeout_raw(
    ms: f64,
    provider: Rc<dyn IAIProvider>,
    system_prompt: JsString,
    content: JsString,
    response_schema: Option<ResponseSchema>,
) -> Result<ProviderResponse, Failure> {
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(content),
    })];
    let mut options = ProviderCallOptions {
        response_schema,
        ..Default::default()
    };
    if ms.is_nan() || ms <= 0.0 {
        // `return provider.chat(...)`: the call now, then the two ticks in which an async
        // function takes over the promise it returns.
        let pending = chat(provider, system_prompt, messages, options);
        yield_now().await;
        return pending.await.map_err(Failure::Seat);
    }
    // The abort cancels the underlying call; the race rejects whether or not the provider
    // honours it.
    let controller = AbortController::new();
    options.signal = Some(controller.signal().clone());
    let seat = chat(provider, system_prompt, messages, options);
    let deadline: Task<Result<ProviderResponse, AppError>> = Task::pending();
    let timer = {
        let deadline = deadline.clone();
        set_timeout(ms, move || {
            // Settled before the abort, so a provider that rejects on the signal at once
            // cannot win the race as the seat's own failure.
            deadline.settle(Err(AppError::new(format!(
                "Consensus review timed out after {}ms",
                number_to_string(ms)
            ))));
            controller.abort(AbortReason::Aborted);
        })
    };
    let won = race(vec![seat, deadline]).await;
    timer.clear();
    let failure = if won.index == 1 {
        Failure::Deadline
    } else {
        Failure::Seat
    };
    won.value.map_err(failure)
}

fn chat(
    provider: Rc<dyn IAIProvider>,
    system_prompt: JsString,
    messages: Vec<ConversationMessage>,
    options: ProviderCallOptions,
) -> Task<Result<ProviderResponse, AppError>> {
    start(async move {
        provider
            .chat(&system_prompt, messages, Vec::new(), Some(options))
            .await
    })
}
