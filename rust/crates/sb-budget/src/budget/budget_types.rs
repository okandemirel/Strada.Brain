//! `budget/budget-types.ts`.

use sb_js::json::Object;

/// `BudgetSource`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetSource {
    Daemon,
    Agent,
    Chat,
    Verification,
}

impl BudgetSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daemon => "daemon",
            Self::Agent => "agent",
            Self::Chat => "chat",
            Self::Verification => "verification",
        }
    }
}

/// `CostMetadata`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CostMetadata {
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    pub agent_id: Option<String>,
    /// The outstanding reservation this cost is charged against.
    pub reservation_id: Option<String>,
    pub task_id: Option<String>,
    pub campaign_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetUsage {
    pub used_usd: f64,
    pub limit_usd: f64,
    pub pct: f64,
}

/// `BudgetEstimates`; its `kind` is always `"estimate"`.
#[derive(Clone, Debug)]
pub struct BudgetEstimates {
    /// Unbilled reservation remainders, never provider charges and never aged out.
    pub outstanding_usd: f64,
    pub reconciled_usd: f64,
    pub by_source: Object,
    pub by_agent: Object,
}

#[derive(Clone, Debug)]
pub struct BudgetSnapshot {
    pub estimates: Option<BudgetEstimates>,
    pub global: GlobalUsage,
    pub breakdown: BudgetBreakdown,
    pub sub_limit_status: SubLimitStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlobalUsage {
    pub daily: BudgetUsage,
    pub monthly: BudgetUsage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetBreakdown {
    pub daemon: f64,
    pub agents: f64,
    pub chat: f64,
    pub verification: f64,
}

#[derive(Clone, Debug)]
pub struct SubLimitStatus {
    pub daemon_exceeded: bool,
    /// Always `{}` in the original.
    pub agent_exceeded: Object,
}

/// NO LIMIT, as against a limit of nothing.
pub const NO_BUDGET_LIMIT: f64 = -1.0;

/// Is a configured limit a real ceiling (including zero), rather than "no limit"?
pub fn has_budget_limit(limit_usd: f64) -> bool {
    limit_usd >= 0.0
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubLimits {
    pub daemon_daily_usd: f64,
    pub agent_default_usd: f64,
    pub verification_pct: f64,
}

/// `UnifiedBudgetConfig`.
#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedBudgetConfig {
    /// A ceiling in USD; 0 means nothing may be spent, -1 means no ceiling.
    pub daily_limit_usd: f64,
    pub monthly_limit_usd: f64,
    pub warn_pct: f64,
    pub sub_limits: SubLimits,
    pub interactive_token_budget: Option<f64>,
    pub task_reservation_usd: Option<f64>,
}

/// `DEFAULT_BUDGET_CONFIG`.
pub const DEFAULT_BUDGET_CONFIG: UnifiedBudgetConfig = UnifiedBudgetConfig {
    daily_limit_usd: NO_BUDGET_LIMIT,
    monthly_limit_usd: NO_BUDGET_LIMIT,
    warn_pct: 0.8,
    sub_limits: SubLimits {
        daemon_daily_usd: 0.0,
        agent_default_usd: 5.0,
        verification_pct: 0.15,
    },
    interactive_token_budget: None,
    task_reservation_usd: Some(0.25),
};

#[derive(Clone, Debug, PartialEq)]
pub struct DailyHistoryEntry {
    pub date: String,
    pub daemon: f64,
    pub agents: f64,
    pub chat: f64,
    pub verification: f64,
    pub total: f64,
}

/// `toBudgetUsage`: a limit of zero with anything spent is fully spent; no limit has no share.
pub fn to_budget_usage(used_usd: f64, limit_usd: f64) -> BudgetUsage {
    let pct = if !has_budget_limit(limit_usd) {
        0.0
    } else if limit_usd == 0.0 {
        if used_usd > 0.0 { 1.0 } else { 0.0 }
    } else {
        used_usd / limit_usd
    };
    BudgetUsage {
        used_usd,
        limit_usd,
        pct,
    }
}
