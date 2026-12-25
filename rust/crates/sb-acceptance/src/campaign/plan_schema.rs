//! `campaign/types.ts`: the planner's output, zod-validated, and the planned ladder.

use std::sync::LazyLock;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::zod::{self, Issues, Schema};

/// `milestonePlanSchema`.
pub fn milestone_plan_schema() -> Schema {
    zod::object([
        ("title", zod::string().min(1).max(200)),
        ("prompt", zod::string().min(40).max(8000)),
        (
            "coveredSections",
            zod::array(zod::string().min(1).max(160))
                .max(40)
                .default_value(Value::Array(Vec::new())),
        ),
        (
            "deliverables",
            zod::array(zod::string().min(1).max(200))
                .max(30)
                .default_value(Value::Array(Vec::new())),
        ),
    ])
}

/// `milestoneLadderSchema`.
pub fn milestone_ladder_schema() -> Schema {
    zod::object([
        (
            "milestones",
            zod::array(milestone_plan_schema()).min(2).max(24),
        ),
        (
            "excluded",
            zod::array(zod::string().min(1).max(200))
                .max(30)
                .default_value(Value::Array(Vec::new())),
        ),
    ])
}

static LADDER: LazyLock<Schema> = LazyLock::new(milestone_ladder_schema);

#[derive(Clone, Debug, PartialEq)]
pub struct MilestonePlan {
    pub title: JsString,
    pub prompt: JsString,
    pub covered_sections: Vec<JsString>,
    pub deliverables: Vec<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MilestoneLadder {
    pub milestones: Vec<MilestonePlan>,
    /// What the planner dropped because the GDD explicitly excludes it.
    pub excluded: Vec<JsString>,
}

/// A validated ladder plus what the measured GDD scope says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedLadder {
    pub ladder: MilestoneLadder,
    /// GDD headings no milestone claims, after one re-plan asked for them.
    pub uncovered_sections: Vec<JsString>,
    /// Headings the GDD has (trivial apparatus removed).
    pub total_sections: f64,
    pub min_milestones: f64,
    pub max_milestones: f64,
}

/// `milestoneLadderSchema.safeParse(value)`.
pub fn parse_milestone_ladder(value: Value) -> Result<MilestoneLadder, Issues> {
    let parsed = LADDER.safe_parse(value)?;
    let object = parsed.as_object().cloned().unwrap_or_default();
    Ok(MilestoneLadder {
        milestones: list(&object, "milestones")
            .iter()
            .map(|m| {
                let m = m.as_object().cloned().unwrap_or_default();
                MilestonePlan {
                    title: string(m.get("title")),
                    prompt: string(m.get("prompt")),
                    covered_sections: strings(&m, "coveredSections"),
                    deliverables: strings(&m, "deliverables"),
                }
            })
            .collect(),
        excluded: strings(&object, "excluded"),
    })
}

fn list(object: &Object, key: &str) -> Vec<Value> {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn string(value: Option<&Value>) -> JsString {
    value.and_then(Value::as_str).cloned().unwrap_or_default()
}

fn strings(object: &Object, key: &str) -> Vec<JsString> {
    list(object, key).iter().map(|v| string(Some(v))).collect()
}
