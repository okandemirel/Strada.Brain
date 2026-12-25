//! The fields of the daemon, its triggers, notifications, quiet hours and digest.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, float_in, int_in, is_valid_time_zone, strings, text};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        (
            "daemonIntervalMs",
            int_in(10000.0, 300000.0).prefault("60000"),
        ),
        (
            "daemonTimezone",
            zod::string()
                .default_value("")
                .refine(|tz| {
                    let tz = text(tz);
                    tz.is_empty() || is_valid_time_zone(&tz)
                })
                .message(
                    "STRADA_DAEMON_TIMEZONE must be an IANA time zone name (e.g. Europe/Istanbul)",
                ),
        ),
        (
            "daemonHeartbeatFile",
            zod::string().default_value("./HEARTBEAT.md"),
        ),
        ("daemonDailyBudget", float_in(0.01, 1000.0).optional()),
        ("daemonBudgetWarnPct", float_in(0.1, 0.99).prefault("0.8")),
        (
            "daemonApprovalTimeoutMin",
            int_in(1.0, 1440.0).prefault("30"),
        ),
        (
            "daemonAutoApproveTools",
            zod::string().transform(|v, _| strings(&v)).prefault(""),
        ),
        (
            "daemonBackoffBase",
            int_in(10000.0, 600000.0).prefault("60000"),
        ),
        (
            "daemonBackoffMax",
            int_in(60000.0, 86400000.0).prefault("3600000"),
        ),
        ("daemonFailureThreshold", int_in(1.0, 20.0).prefault("3")),
        ("daemonIdlePause", bool_from_string(false)),
        ("webhookSecret", zod::string().optional()),
        ("webhookRateLimit", zod::string().default_value("10/min")),
        (
            "daemonDedupWindowMs",
            int_in(0.0, 3600000.0).prefault("300000"),
        ),
        (
            "daemonDefaultDebounceMs",
            int_in(100.0, 60000.0).prefault("500"),
        ),
        ("checklistMorningHour", int_in(0.0, 23.0).prefault("9")),
        ("checklistAfternoonHour", int_in(0.0, 23.0).prefault("14")),
        ("checklistEveningHour", int_in(0.0, 23.0).prefault("18")),
        (
            "triggerFireRetentionDays",
            int_in(1.0, 365.0).prefault("30"),
        ),
        ("stradaDigestEnabled", bool_from_string(true)),
        (
            "stradaDigestSchedule",
            zod::string().default_value("0 9 * * *"),
        ),
        (
            "stradaNotifyMinLevel",
            zod::enumeration(["silent", "low", "medium", "high", "critical"]).default_value("low"),
        ),
        (
            "stradaNotifySilent",
            zod::string().default_value("dashboard"),
        ),
        ("stradaNotifyLow", zod::string().default_value("dashboard")),
        (
            "stradaNotifyMedium",
            zod::string().default_value("dashboard"),
        ),
        (
            "stradaNotifyHigh",
            zod::string().default_value("chat,dashboard"),
        ),
        (
            "stradaNotifyCritical",
            zod::string().default_value("chat,dashboard"),
        ),
        ("stradaQuietStart", int_in(0.0, 23.0).optional()),
        ("stradaQuietEnd", int_in(0.0, 23.0).prefault("8")),
        (
            "stradaQuietBufferMax",
            int_in(10.0, 10000.0).prefault("100"),
        ),
        (
            "stradaDashboardHistoryDepth",
            int_in(1.0, 1000.0).prefault("10"),
        ),
    ]
}
