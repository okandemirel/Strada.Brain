//! The fields of identity and language.

use sb_js::zod::{self, Schema};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("agentName", zod::string().default_value("Strada Brain")),
        (
            "language",
            zod::enumeration(["en", "tr", "ja", "ko", "zh", "de", "es", "fr"]).default_value("en"),
        ),
    ]
}
