//! The fields of auto-update.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, int_text};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("autoUpdateEnabled", bool_from_string(true)),
        (
            "autoUpdateIntervalHours",
            int_text()
                .pipe(zod::number().int().positive())
                .prefault("6"),
        ),
        (
            "autoUpdateIdleTimeoutMin",
            int_text()
                .pipe(zod::number().int().positive())
                .prefault("5"),
        ),
        (
            "autoUpdateBuildTimeoutMin",
            int_text()
                .pipe(zod::number().int().positive().max(240.0))
                .prefault("15"),
        ),
        (
            "autoUpdateChannel",
            zod::enumeration(["stable", "latest"]).default_value("latest"),
        ),
        ("autoUpdateNotify", bool_from_string(true)),
        ("autoUpdateAutoRestart", bool_from_string(true)),
    ]
}
