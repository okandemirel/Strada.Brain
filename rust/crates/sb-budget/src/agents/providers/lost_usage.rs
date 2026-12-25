//! `agents/providers/lost-usage.ts`: tokens consumed by attempts that did not become the answer.

use sb_contracts::AppError;
use sb_contracts::CarriedUsage;
pub use sb_contracts::LostUsagePart;
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, TokenUsage};

/// Sum two usages (the superseded attempt onto whatever is already carried).
pub fn merge_token_usage(a: Option<&TokenUsage>, b: &TokenUsage) -> TokenUsage {
    let Some(a) = a else { return b.clone() };
    let add = |x: Option<f64>, y: Option<f64>| {
        (x.is_some() || y.is_some()).then(|| x.unwrap_or(0.0) + y.unwrap_or(0.0))
    };
    TokenUsage {
        input_tokens: a.input_tokens + b.input_tokens,
        output_tokens: a.output_tokens + b.output_tokens,
        total_tokens: a.total_tokens + b.total_tokens,
        cache_creation_input_tokens: add(
            a.cache_creation_input_tokens,
            b.cache_creation_input_tokens,
        ),
        cache_read_input_tokens: add(a.cache_read_input_tokens, b.cache_read_input_tokens),
        cache_read_field: None,
    }
}

/// Who a chain member is: its provider name and model.
pub type MemberLookup = Box<dyn Fn(usize) -> (String, Option<String>)>;

/// They ride on the response that finally answers, or on the error when nothing does.
pub struct LostUsage {
    member: MemberLookup,
    total: Option<TokenUsage>,
    parts: Vec<LostUsagePart>,
}

impl LostUsage {
    pub fn new(member: MemberLookup) -> Self {
        Self {
            member,
            total: None,
            parts: Vec::new(),
        }
    }

    pub fn add(&mut self, idx: usize, usage: &TokenUsage) {
        self.total = Some(merge_token_usage(self.total.as_ref(), usage));
        let (provider, model) = (self.member)(idx);
        match self
            .parts
            .iter_mut()
            .find(|p| p.provider == provider && p.model == model)
        {
            Some(hit) => hit.usage = merge_token_usage(Some(&hit.usage), usage),
            None => self.parts.push(LostUsagePart {
                provider,
                model,
                usage: usage.clone(),
            }),
        }
    }

    /// The lost spend on the response that finally answered.
    pub fn on_response(&self, mut r: ProviderResponse) -> ProviderResponse {
        if let Some(total) = &self.total {
            r.auxiliary_usage = Some(merge_token_usage(r.auxiliary_usage.as_ref(), total));
        }
        r
    }

    /// The lost spend, and who spent it, on the error thrown when nothing answered.
    pub fn on_error(&self, mut err: AppError) -> AppError {
        if let Some(total) = &self.total {
            err.spend = Some(Box::new(CarriedUsage {
                usage: Some(total.clone()),
                usage_by: self.parts.clone(),
            }));
        }
        err
    }
}

/// Drop the spend an error carries once it has been billed.
pub fn forget_billed_usage(mut err: AppError) -> AppError {
    err.spend = None;
    err
}
