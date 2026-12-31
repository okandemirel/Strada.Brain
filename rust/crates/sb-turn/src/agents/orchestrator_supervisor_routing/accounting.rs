//! Booking the spend of one provider call.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::security::rate_limiter::RateLimiter;
use sb_values::common::cost_model::CacheableTokenUsage;

/// `MetricsCollector.recordTokenUsage`.
pub trait UsageMetrics {
    fn record_token_usage(&self, input_tokens: f64, output_tokens: f64, provider_name: &str);
}

impl UsageMetrics for MetricsCollector {
    fn record_token_usage(&self, input_tokens: f64, output_tokens: f64, provider_name: &str) {
        MetricsCollector::record_token_usage(self, input_tokens, output_tokens, provider_name);
    }
}

/// `RateLimiter.recordTokenUsage`; the model and the cache counts travel in `usage`.
pub trait UsageRateLimiter {
    fn record_token_usage(
        &self,
        usage: CacheableTokenUsage,
        provider_name: &str,
    ) -> Result<(), AppError>;
}

impl UsageRateLimiter for RateLimiter {
    fn record_token_usage(
        &self,
        usage: CacheableTokenUsage,
        provider_name: &str,
    ) -> Result<(), AppError> {
        RateLimiter::record_token_usage(self, usage, provider_name)
            .map_err(|e| AppError::new(e.to_string()))
    }
}

pub fn record_provider_usage(
    metrics: Option<&dyn UsageMetrics>,
    rate_limiter: Option<&dyn UsageRateLimiter>,
    provider_name: &str,
    usage: Option<&TokenUsage>,
    on_usage: Option<&dyn Fn(TaskUsageEvent) -> Result<(), sb_contracts::AppError>>,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let input_tokens = usage.map_or(0.0, |u| u.input_tokens);
    let output_tokens = usage.map_or(0.0, |u| u.output_tokens);
    let cache_creation = usage.and_then(|u| u.cache_creation_input_tokens);
    let cache_read = usage.and_then(|u| u.cache_read_input_tokens);
    if let Some(metrics) = metrics {
        metrics.record_token_usage(input_tokens, output_tokens, provider_name);
    }
    // The model prices the run.
    if let Some(limiter) = rate_limiter {
        limiter.record_token_usage(
            CacheableTokenUsage {
                input_tokens,
                output_tokens,
                cache_creation_input_tokens: cache_creation,
                cache_read_input_tokens: cache_read,
                model: model_id.map(str::to_owned),
            },
            provider_name,
        )?;
    }
    if let Some(on_usage) = on_usage {
        on_usage(TaskUsageEvent {
            provider: provider_name.to_owned(),
            model: model_id.map(str::to_owned),
            input_tokens,
            output_tokens,
            cache_creation_input_tokens: cache_creation,
            cache_read_input_tokens: cache_read,
        })?;
    }
    Ok(())
}
