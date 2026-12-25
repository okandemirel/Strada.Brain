//! Rate limits, learning, tool chains, routing, consensus, updates and the budget.

use sb_contracts::config::subsystem_config_types::{
    BayesianConfig, ChainResilienceConfig, CrossSessionConfig, ScopeFilterMode, ToolChainConfig,
};

use super::Fields;
use crate::config::config_types::types::limits::{BudgetConfig, RateLimitConfig};
use crate::config::config_types::{
    AutoUpdateConfig, ConsensusConfig, ConsensusMode, LearningPipelineV2Config, RoutingConfig,
    RoutingPreset, UpdateChannel, WebConfig,
};

pub(super) fn rate_limit(f: &Fields) -> RateLimitConfig {
    RateLimitConfig {
        enabled: f.flag("rateLimitEnabled"),
        messages_per_minute: f.opt_num("rateLimitMessagesPerMinute"),
        messages_per_hour: f.opt_num("rateLimitMessagesPerHour"),
        tokens_per_day: f.opt_num("rateLimitTokensPerDay"),
        daily_budget_usd: f.opt_num("rateLimitDailyBudgetUsd"),
        monthly_budget_usd: f.opt_num("rateLimitMonthlyBudgetUsd"),
    }
}

pub(super) fn web(f: &Fields) -> WebConfig {
    WebConfig {
        port: f.num("webChannelPort"),
    }
}

pub(super) fn bayesian(f: &Fields) -> BayesianConfig {
    BayesianConfig {
        enabled: f.flag("bayesianEnabled"),
        deprecated_threshold: f.num("bayesianDeprecatedThreshold"),
        active_threshold: f.num("bayesianActiveThreshold"),
        evolution_threshold: f.num("bayesianEvolutionThreshold"),
        auto_evolve_threshold: f.num("bayesianAutoEvolveThreshold"),
        max_initial: f.num("bayesianMaxInitial"),
        cooling_period_days: f.num("bayesianCoolingPeriodDays"),
        cooling_min_observations: f.num("bayesianCoolingMinObservations"),
        cooling_max_failures: f.num("bayesianCoolingMaxFailures"),
        promotion_min_observations: f.num("bayesianPromotionMinObservations"),
        verdict_clean_success: f.num("bayesianVerdictCleanSuccess"),
        verdict_retry_success: f.num("bayesianVerdictRetrySuccess"),
        verdict_failure: f.num("bayesianVerdictFailure"),
    }
}

pub(super) fn learning_pipeline(f: &Fields) -> LearningPipelineV2Config {
    LearningPipelineV2Config {
        confidence_weights: f.opt_numbers("stradaConfidenceWeights").unwrap_or_default(),
        max_instincts: f.num("stradaMaxInstincts"),
        detection_window_size: f.num("stradaDetectionWindowSize"),
        periodic_extraction_interval: f.num("stradaPeriodicExtractionInterval"),
    }
}

pub(super) fn tool_chain(f: &Fields) -> ToolChainConfig {
    ToolChainConfig {
        enabled: f.flag("toolChainEnabled"),
        min_occurrences: f.num("toolChainMinOccurrences"),
        success_rate_threshold: f.num("toolChainSuccessRateThreshold"),
        max_active: f.num("toolChainMaxActive"),
        max_age_days: f.num("toolChainMaxAgeDays"),
        llm_budget_per_cycle: f.num("toolChainLlmBudgetPerCycle"),
        min_chain_length: f.num("toolChainMinChainLength"),
        max_chain_length: f.num("toolChainMaxChainLength"),
        detection_interval_ms: f.num("toolChainDetectionIntervalMs"),
        resilience: ChainResilienceConfig {
            rollback_enabled: f.flag("chainRollbackEnabled"),
            parallel_enabled: f.flag("chainParallelEnabled"),
            max_parallel_branches: f.num("chainMaxParallelBranches"),
            compensation_timeout_ms: f.num("chainCompensationTimeoutMs"),
        },
    }
}

pub(super) fn cross_session(f: &Fields) -> CrossSessionConfig {
    CrossSessionConfig {
        enabled: f.flag("crossSessionEnabled"),
        max_age_days: f.num("crossSessionMaxAgeDays"),
        scope_filter: f.pick(
            "crossSessionScopeFilter",
            ScopeFilterMode::parse,
            ScopeFilterMode::ProjectAndUniversal,
        ),
        recency_boost: f.num("crossSessionRecencyBoost"),
        scope_boost: f.num("crossSessionScopeBoost"),
        promotion_threshold: f.num("crossSessionPromotionThreshold"),
    }
}

pub(super) fn routing(f: &Fields) -> RoutingConfig {
    RoutingConfig {
        preset: f.pick(
            "routingPreset",
            RoutingPreset::parse,
            RoutingPreset::Balanced,
        ),
        phase_switching: f.flag("routingPhaseSwitching"),
    }
}

pub(super) fn consensus(f: &Fields) -> ConsensusConfig {
    ConsensusConfig {
        mode: f.pick("consensusMode", ConsensusMode::parse, ConsensusMode::Auto),
        threshold: f.num("consensusThreshold"),
        max_providers: f.num("consensusMaxProviders"),
    }
}

pub(super) fn auto_update(f: &Fields) -> AutoUpdateConfig {
    AutoUpdateConfig {
        enabled: f.flag("autoUpdateEnabled"),
        interval_hours: f.num("autoUpdateIntervalHours"),
        idle_timeout_min: f.num("autoUpdateIdleTimeoutMin"),
        build_timeout_min: f.opt_num("autoUpdateBuildTimeoutMin"),
        channel: f.pick(
            "autoUpdateChannel",
            UpdateChannel::parse,
            UpdateChannel::Stable,
        ),
        notify: f.flag("autoUpdateNotify"),
        auto_restart: f.flag("autoUpdateAutoRestart"),
    }
}

pub(super) fn budget(f: &Fields) -> BudgetConfig {
    BudgetConfig {
        daily_limit_usd: f.num("stradaBudgetDailyUsd"),
        monthly_limit_usd: f.num("stradaBudgetMonthlyUsd"),
        warn_pct: f.num("stradaBudgetWarnPct"),
    }
}
