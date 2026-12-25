//! `common/cost-model.ts`: per-provider token cost rates.
//!
//! The table, the lookup and the two sets are module state, kept per thread: one thread owns
//! state.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};

/// USD per 1M tokens. A rate the original would read as `undefined` is NaN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelRates {
    pub input: f64,
    pub output: f64,
}

/// Where a cost figure's rate came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CostRateSource {
    Model,
    Table,
    FreeModel,
    Fallback,
}

impl CostRateSource {
    pub fn as_str(self) -> &'static str {
        match self {
            CostRateSource::Model => "model",
            CostRateSource::Table => "table",
            CostRateSource::FreeModel => "free-model",
            CostRateSource::Fallback => "fallback",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedCostRates {
    pub input: f64,
    pub output: f64,
    pub source: CostRateSource,
}

/// The price of one model on one provider, `None` when it is unknown.
pub type ModelPriceLookup = dyn Fn(&str, &str) -> Option<ModelRates>;

pub const DEFAULT_COST: ModelRates = ModelRates {
    input: 2.0,
    output: 10.0,
};

const INITIAL_COSTS: [(&str, f64, f64); 16] = [
    ("claude", 3.0, 15.0),
    ("openai", 2.5, 10.0),
    ("deepseek", 0.14, 0.28),
    ("groq", 0.05, 0.08),
    ("mistral", 0.25, 0.25),
    ("ollama", 0.0, 0.0),
    ("gemini", 0.075, 0.3),
    ("kimi", 0.7, 1.4),
    ("qwen", 0.8, 2.0),
    ("minimax", 0.3, 1.2),
    ("together", 0.27, 0.85),
    ("fireworks", 0.22, 0.88),
    ("opencode", 0.6, 3.0),
    ("opencode2", 0.6, 3.0),
    ("opencode3", 0.6, 3.0),
    ("openrouter", 1.75, 14.0),
];

/// What a plain object answers for although nothing was stored under the name.
const PROTOTYPE_MEMBERS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

struct State {
    table: Vec<(String, ModelRates)>,
    lookup: Option<Rc<ModelPriceLookup>>,
    unpriced: Vec<String>,
    flat_fee: Vec<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        table: INITIAL_COSTS
            .iter()
            .map(|&(name, input, output)| (name.to_owned(), ModelRates { input, output }))
            .collect(),
        lookup: None,
        unpriced: Vec::new(),
        flat_fee: Vec::new(),
    });
}

/// `PROVIDER_COSTS`, in its order.
pub fn provider_costs() -> Vec<(String, ModelRates)> {
    STATE.with_borrow(|s| s.table.clone())
}

/// `PROVIDER_COSTS[provider] = rates`.
pub fn set_provider_cost(provider: &str, rates: ModelRates) {
    STATE.with_borrow_mut(|s| match s.table.iter_mut().find(|(n, _)| n == provider) {
        Some(entry) => entry.1 = rates,
        None => s.table.push((provider.to_owned(), rates)),
    });
}

/// `delete PROVIDER_COSTS[provider]`.
pub fn delete_provider_cost(provider: &str) {
    STATE.with_borrow_mut(|s| s.table.retain(|(n, _)| n != provider));
}

/// Installs the lookup; the returned function removes it unless another has replaced it.
pub fn install_model_price_lookup(lookup: Rc<ModelPriceLookup>) -> impl Fn() {
    STATE.with_borrow_mut(|s| s.lookup = Some(lookup.clone()));
    move || {
        STATE.with_borrow_mut(|s| {
            let same = s
                .lookup
                .as_ref()
                .is_some_and(|now| std::ptr::addr_eq(Rc::as_ptr(now), Rc::as_ptr(&lookup)));
            if same {
                s.lookup = None;
            }
        });
    }
}

/// `isFreeModelId`: `/(-|:)free$/i`.
pub fn is_free_model_id(model: &str) -> bool {
    let bytes = model.as_bytes();
    bytes.len().checked_sub(5).is_some_and(|at| {
        matches!(bytes.get(at), Some(b'-' | b':'))
            && bytes
                .get(at + 1..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(b"free"))
    })
}

/// Provider names that hit the fallback rate since process start.
pub fn get_unpriced_providers_seen() -> Vec<String> {
    STATE.with_borrow(|s| s.unpriced.clone())
}

/// The per-1M rates for a (provider, model) pair and where they came from.
pub fn resolve_cost_rates(provider: &str, model: Option<&str>) -> ResolvedCostRates {
    if let Some(known) = known_cost_rates(provider, model) {
        return known;
    }
    let first = STATE.with_borrow_mut(|s| {
        let first = !s.unpriced.iter().any(|seen| seen == provider);
        if first {
            s.unpriced.push(provider.to_owned());
        }
        first
    });
    if first {
        let mut meta = Meta::new();
        meta.insert("provider", Value::from(provider));
        meta.insert("model", model.map_or(Value::Null, Value::from));
        meta.insert("fallbackInputPer1M", Value::Number(DEFAULT_COST.input));
        meta.insert("fallbackOutputPer1M", Value::Number(DEFAULT_COST.output));
        // A log call never fails its caller here.
        let _ = get_logger_safe().warn(
            "Unpriced provider — spend is being estimated at the fallback rate, not measured",
            Some(meta),
        );
    }
    ResolvedCostRates {
        input: DEFAULT_COST.input,
        output: DEFAULT_COST.output,
        source: CostRateSource::Fallback,
    }
}

fn known_cost_rates(provider: &str, model: Option<&str>) -> Option<ResolvedCostRates> {
    let resolved = |rates: ModelRates, source| ResolvedCostRates {
        input: rates.input,
        output: rates.output,
        source,
    };
    let model = model.filter(|m| !m.is_empty());
    if model.is_some_and(is_free_model_id) {
        let free = ModelRates {
            input: 0.0,
            output: 0.0,
        };
        return Some(resolved(free, CostRateSource::FreeModel));
    }
    let (table, lookup) = STATE.with_borrow(|s| {
        let own = s.table.iter().find(|(n, _)| n == provider).map(|(_, r)| *r);
        (own, s.lookup.clone())
    });
    // A member of `Object.prototype` is found in any object, and holds no rates.
    let table = table.or_else(|| {
        PROTOTYPE_MEMBERS.contains(&provider).then_some(ModelRates {
            input: f64::NAN,
            output: f64::NAN,
        })
    });
    // A zero table rate is a fact about the account, so no model price overrides it.
    if let Some(table) = table.filter(|t| t.input == 0.0 && t.output == 0.0) {
        return Some(resolved(table, CostRateSource::Table));
    }
    // Called with no borrow held: the lookup may read this module.
    let own = model.and_then(|model| lookup.and_then(|find| find(provider, model)));
    if let Some(own) = own {
        return Some(resolved(own, CostRateSource::Model));
    }
    table.map(|t| resolved(t, CostRateSource::Table))
}

/// Does a call on this seat cost nothing? Asking neither warns nor records the provider.
pub fn is_free_seat(provider: &str, model: Option<&str>) -> bool {
    known_cost_rates(provider, model).is_some_and(|r| r.input == 0.0 && r.output == 0.0)
}

/// Zeroes a provider's metered rates for flat-fee (subscription) auth.
pub fn mark_provider_flat_fee(provider: &str) {
    set_provider_cost(
        provider,
        ModelRates {
            input: 0.0,
            output: 0.0,
        },
    );
    STATE.with_borrow_mut(|s| {
        if !s.flat_fee.iter().any(|f| f == provider) {
            s.flat_fee.push(provider.to_owned());
        }
    });
}

pub fn is_flat_fee_provider(provider: &str) -> bool {
    STATE.with_borrow(|s| s.flat_fee.iter().any(|f| f == provider))
}

/// Usage carrying the cached share of the prompt (a subset of `input_tokens`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CacheableTokenUsage {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_creation_input_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
    pub model: Option<String>,
}

/// `Math.max(0, n)`.
fn at_least_zero(n: f64) -> f64 {
    if n.is_nan() || n > 0.0 { n } else { 0.0 }
}

/// Cache-aware cost estimate in USD.
pub fn estimate_cost_with_cache(usage: &CacheableTokenUsage, provider: &str) -> f64 {
    let rates = resolve_cost_rates(provider, usage.model.as_deref());
    let (write, read) = match provider {
        "claude" => (1.25, 0.1),
        "openai" => (1.0, 0.5),
        name if PROTOTYPE_MEMBERS.contains(&name) => (f64::NAN, f64::NAN),
        _ => (1.0, 1.0),
    };
    let cache_write = at_least_zero(usage.cache_creation_input_tokens.unwrap_or(0.0));
    let cache_read = at_least_zero(usage.cache_read_input_tokens.unwrap_or(0.0));
    let plain_input = at_least_zero(usage.input_tokens - cache_write - cache_read);
    (plain_input * rates.input
        + cache_write * rates.input * write
        + cache_read * rates.input * read
        + usage.output_tokens * rates.output)
        / 1_000_000.0
}
