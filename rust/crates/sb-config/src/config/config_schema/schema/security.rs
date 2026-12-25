//! The fields of security.

use sb_js::zod::{self, Schema};

use super::super::parse::bool_from_string;

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("jwtSecret", zod::string().min(1).optional()),
        ("requireMfa", bool_from_string(false)),
        ("requireEditConfirmation", bool_from_string(true)),
        ("readOnlyMode", bool_from_string(false)),
    ]
}
