//! `campaign/campaign-report-parsers.ts`: the stored JSON of a campaign's two reports, read
//! back; a damaged one reads as absent.

use sb_js::json::{self, Object, Value};
use sb_js::{DepthGuard, JsString};

use super::model::{GateMode, IndependentReview, PlanCoverage, ReviewGate};

/// `value !== null && typeof value === "object" && !Array.isArray(value)`.
pub fn is_record(value: &Value) -> bool {
    matches!(value, Value::Object(_))
}

fn strings(value: Option<&Value>) -> Option<Vec<&JsString>> {
    value?.as_array()?.iter().map(Value::as_str).collect()
}

fn lossy(list: Vec<&JsString>) -> Vec<String> {
    list.iter().map(|s| s.to_string_lossy()).collect()
}

pub fn parse_independent_review(raw: &JsString) -> Option<IndependentReview> {
    let p = json::parse_js(raw).ok()?;
    let ok = p.get("ok")?.as_bool()?;
    let model = p.get("model")?.as_str()?.to_string_lossy();
    let gate = p.get("gate").filter(|g| is_record(g)).and_then(|g| {
        // What the review's findings did to the ledger (W13); a damaged record is dropped,
        // never half-read.
        Some(ReviewGate {
            reopened: lossy(strings(g.get("reopened"))?),
            added: lossy(strings(g.get("added"))?),
            disclosed: strings(g.get("disclosed"))?.into_iter().cloned().collect(),
            mode: g
                .get("mode")
                .and_then(Value::as_str)
                .and_then(|m| GateMode::parse(&m.to_string_lossy())),
        })
    });
    Some(IndependentReview {
        ok,
        model,
        text: p
            .get("text")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default(),
        ms: p.get("ms").and_then(Value::as_number).unwrap_or(0.0),
        error: p.get("error").and_then(Value::as_str).cloned(),
        gate,
    })
}

/// The nesting at which joining an array runs out of stack in Node.
const JOIN_DEPTH: usize = 3000;

/// `String(value)` of a parsed JSON value; `None` where it throws.
fn js_string_of(value: &Value, depth: &mut DepthGuard) -> Option<JsString> {
    Some(match value {
        Value::Undefined => JsString::from("undefined"),
        Value::Null => JsString::from("null"),
        Value::Bool(b) => JsString::from(if *b { "true" } else { "false" }),
        Value::Number(n) => JsString::from(sb_js::number::number_to_string(*n)),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut units: Vec<u16> = Vec::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    units.push(u16::from(b','));
                }
                if !matches!(item, Value::Null | Value::Undefined) {
                    let text = depth.enter(|deeper| js_string_of(item, deeper)).ok()??;
                    units.extend_from_slice(text.units());
                }
            }
            JsString::from_units(units)
        }
        // An own `toString` that came out of JSON is not callable, and `valueOf` gives no
        // primitive.
        Value::Object(o) if o.contains_key("toString") => return None,
        Value::Object(_) => JsString::from("[object Object]"),
    })
}

fn string_list(p: &Object, key: &str) -> Option<Vec<JsString>> {
    match p.get(key).and_then(Value::as_array) {
        Some(items) => items
            .iter()
            .map(|item| js_string_of(item, &mut DepthGuard::new(JOIN_DEPTH)))
            .collect(),
        None => Some(Vec::new()),
    }
}

pub fn parse_plan_coverage(raw: &JsString) -> Option<PlanCoverage> {
    let value = json::parse_js(raw).ok()?;
    let p = value.as_object()?;
    let number = |key: &str| p.get(key).and_then(Value::as_number);
    Some(PlanCoverage {
        covered: number("covered")?,
        total: number("total")?,
        uncovered: string_list(p, "uncovered")?,
        excluded: string_list(p, "excluded")?,
        min_milestones: number("minMilestones").unwrap_or(0.0),
        max_milestones: number("maxMilestones").unwrap_or(0.0),
    })
}
