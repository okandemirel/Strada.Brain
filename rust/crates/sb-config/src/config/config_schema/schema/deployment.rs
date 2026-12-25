//! The fields of deployment and autonomous mode.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, int_in};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("deployEnabled", bool_from_string(false)),
        ("deployScriptPath", zod::string().optional()),
        ("deployTestCommand", zod::string().default_value("npm test")),
        ("deployTargetBranch", zod::string().default_value("main")),
        ("deployRequireCleanGit", bool_from_string(true)),
        (
            "deployTestTimeoutMs",
            int_in(10000.0, 600000.0).prefault("300000"),
        ),
        (
            "deployExecutionTimeoutMs",
            int_in(30000.0, 1800000.0).prefault("600000"),
        ),
        ("deployCooldownMinutes", int_in(1.0, 1440.0).prefault("30")),
        (
            "deployNotificationUrgency",
            zod::enumeration(["low", "medium", "high", "critical"]).default_value("high"),
        ),
        ("deployPostScriptPath", zod::string().optional()),
        ("deployRollbackScriptPath", zod::string().optional()),
        ("autonomousDefaultEnabled", bool_from_string(false)),
        ("autonomousDefaultHours", int_in(1.0, 168.0).prefault("24")),
    ]
}
