//! The fields of model intelligence and selection.

use super::super::parse::bool_from_string;
use sb_js::zod::Schema;

use crate::config::model_selection_settings::schema_fields as model_schema_fields;

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    let mut out = Vec::new();
    out.extend([("modelIntelligenceEnabled", bool_from_string(true))]);
    out.extend(model_schema_fields());
    out
}
