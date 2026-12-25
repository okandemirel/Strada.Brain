//! The daemon, notifications, quiet hours and the digest.

use sb_contracts::config::subsystem_config_types::{
    DaemonBackoffConfig, DaemonBudgetConfig, DaemonBudgetScope, DaemonConfig,
    DaemonHeartbeatConfig, DaemonSecurityConfig, DaemonTriggersConfig, DigestConfig,
    NotificationConfig, QuietHoursConfig, UrgencyLevel,
};

use super::Fields;
use crate::config::config::loader::Host;

/// `daemonTimezone || Intl…timeZone`; empty where the runtime knows no zone.
fn zone(f: &Fields, host: &Host) -> String {
    f.opt("daemonTimezone")
        .filter(|zone| !zone.is_empty())
        .or_else(|| host.time_zone.clone())
        .unwrap_or_default()
}

pub(super) fn daemon(f: &Fields) -> DaemonConfig {
    let own_budget = f.opt_num("daemonDailyBudget");
    let system_budget = f
        .opt_num("stradaBudgetDailyUsd")
        .filter(|limit| *limit >= 0.0);
    DaemonConfig {
        heartbeat: DaemonHeartbeatConfig {
            interval_ms: f.num("daemonIntervalMs"),
            heartbeat_file: f.str("daemonHeartbeatFile"),
            idle_pause: f.flag("daemonIdlePause"),
        },
        security: DaemonSecurityConfig {
            approval_timeout_min: f.num("daemonApprovalTimeoutMin"),
            auto_approve_tools: f.strings("daemonAutoApproveTools"),
        },
        budget: DaemonBudgetConfig {
            // The daemon has no envelope of its own unless a sub-limit is set: it takes its
            // share of the system's daily budget. A ceiling of zero is its ceiling too.
            daily_budget_usd: own_budget.or(system_budget),
            // What is measured has to match what the limit is scoped to.
            limit_scope: Some(if own_budget.is_some() {
                DaemonBudgetScope::Daemon
            } else {
                DaemonBudgetScope::System
            }),
            warn_pct: f.num("daemonBudgetWarnPct"),
        },
        backoff: DaemonBackoffConfig {
            base_cooldown_ms: f.num("daemonBackoffBase"),
            max_cooldown_ms: f.num("daemonBackoffMax"),
            failure_threshold: f.num("daemonFailureThreshold"),
        },
        timezone: f.str("daemonTimezone"),
        triggers: DaemonTriggersConfig {
            webhook_secret: f.opt("webhookSecret"),
            webhook_rate_limit: f.str("webhookRateLimit"),
            dedup_window_ms: f.num("daemonDedupWindowMs"),
            default_debounce_ms: f.num("daemonDefaultDebounceMs"),
            checklist_morning_hour: f.num("checklistMorningHour"),
            checklist_afternoon_hour: f.num("checklistAfternoonHour"),
            checklist_evening_hour: f.num("checklistEveningHour"),
        },
        trigger_fire_retention_days: f.num("triggerFireRetentionDays"),
    }
}

/// The channel names of a comma list that are known.
fn channels(f: &Fields, key: &str) -> Vec<String> {
    f.str(key)
        .split(',')
        .map(sb_js::trim)
        .filter(|channel| ["chat", "dashboard"].contains(channel))
        .map(str::to_owned)
        .collect()
}

pub(super) fn notification(f: &Fields) -> NotificationConfig {
    NotificationConfig {
        min_level: f.pick(
            "stradaNotifyMinLevel",
            UrgencyLevel::parse,
            UrgencyLevel::Low,
        ),
        routing: [
            (UrgencyLevel::Silent, "stradaNotifySilent"),
            (UrgencyLevel::Low, "stradaNotifyLow"),
            (UrgencyLevel::Medium, "stradaNotifyMedium"),
            (UrgencyLevel::High, "stradaNotifyHigh"),
            (UrgencyLevel::Critical, "stradaNotifyCritical"),
        ]
        .map(|(level, key)| (level, channels(f, key)))
        .into(),
        grouping_window_ms: 30_000.0,
    }
}

pub(super) fn quiet_hours(f: &Fields, host: &Host) -> QuietHoursConfig {
    let start = f.opt_num("stradaQuietStart");
    QuietHoursConfig {
        enabled: start.is_some(),
        start_hour: start.unwrap_or(22.0),
        end_hour: f.num("stradaQuietEnd"),
        timezone: zone(f, host),
        buffer_max: f.num("stradaQuietBufferMax"),
    }
}

pub(super) fn digest(f: &Fields, host: &Host) -> DigestConfig {
    DigestConfig {
        enabled: f.flag("stradaDigestEnabled"),
        schedule: f.str("stradaDigestSchedule"),
        timezone: zone(f, host),
        dashboard_history_depth: f.num("stradaDashboardHistoryDepth"),
    }
}
