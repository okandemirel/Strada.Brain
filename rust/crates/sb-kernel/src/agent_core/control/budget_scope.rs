//! `agent-core/control/budget-scope.ts`: which run's budget a provider call spends. The budget
//! follows the chain of calls, not the arguments.

use std::future::Future;
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::{Budget, TokenUsage};
use sb_contracts::agents::providers::provider_core_interface::TokenUsage as ProviderTokenUsage;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{ambient_of, ambient_scope, with_ambient};
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

/// The log line of a call recorded with no run's budget in scope.
pub const UNSCOPED_DEBIT_LOG: &str =
    "[run-budget] provider usage recorded outside any run's Budget: no token or cost gate sees it";

/// `None` is the `null` store: it hides the budget of the outer chain.
struct RunBudget(Option<Rc<dyn Budget>>);

/// Runs `run` with `budget` as the budget of every provider call recorded inside it. `None` says
/// the work belongs to no run of its own.
pub fn with_run_budget<R>(budget: Option<Rc<dyn Budget>>, run: impl FnOnce() -> R) -> R {
    ambient_scope(RunBudget(budget), run)
}

/// [`with_run_budget`] around an async function: `start` it or await it where TypeScript calls.
pub fn with_run_budget_async<F: Future>(
    budget: Option<Rc<dyn Budget>>,
    future: F,
) -> impl Future<Output = F::Output> {
    with_ambient(RunBudget(budget), future)
}

/// The budget of the run this code runs inside.
pub fn run_budget() -> Option<Rc<dyn Budget>> {
    ambient_of::<RunBudget>().and_then(|scope| scope.0.clone())
}

/// Debits one served call from the running run's budget; outside a run it debits nothing, and
/// says so.
pub fn debit_run_budget(
    usage: Option<&ProviderTokenUsage>,
    provider_name: &str,
    model_id: Option<&str>,
) {
    if let Some(budget) = run_budget() {
        budget.debit(to_budget_usage(usage, provider_name, model_id));
        return;
    }
    let Some(usage) = usage else { return };
    if usage.input_tokens > 0.0 || usage.output_tokens > 0.0 {
        let mut meta = Meta::new();
        meta.insert("provider", Value::String(provider_name.into()));
        meta.insert(
            "model",
            model_id.map_or(Value::Undefined, |m| Value::String(m.into())),
        );
        meta.insert("inputTokens", Value::Number(usage.input_tokens));
        meta.insert("outputTokens", Value::Number(usage.output_tokens));
        let _ = get_logger_safe().warn(UNSCOPED_DEBIT_LOG, Some(meta));
    }
}

/// Provider usage as budget usage, with the call's estimated cost. `model_id` is the model that
/// served the call: it is what prices a free-tier model at zero.
pub fn to_budget_usage(
    usage: Option<&ProviderTokenUsage>,
    provider_name: &str,
    model_id: Option<&str>,
) -> TokenUsage {
    let input_tokens = usage.map_or(0.0, |u| u.input_tokens);
    let output_tokens = usage.map_or(0.0, |u| u.output_tokens);
    // Cache-aware, like the ledger.
    let cost_usd = estimate_cost_with_cache(
        &CacheableTokenUsage {
            input_tokens,
            output_tokens,
            cache_creation_input_tokens: usage.and_then(|u| u.cache_creation_input_tokens),
            cache_read_input_tokens: usage.and_then(|u| u.cache_read_input_tokens),
            model: model_id.map(str::to_owned),
        },
        provider_name,
    );
    TokenUsage {
        input_tokens,
        output_tokens,
        cost_usd: Some(cost_usd),
    }
}
