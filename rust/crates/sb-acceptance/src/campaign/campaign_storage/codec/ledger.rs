//! The requirement ledger.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::{Obj, array, flag, js, js_strings, list, merge, number, object, string, strings, word};
use crate::campaign::gdd_claims::ClaimKind;
use crate::campaign::requirement_rows::PLAN_EXCLUSION_PREFIX;
use crate::campaign::scope_types::{
    AcceptanceCheckRef, NumberingGap, OwnershipReason, RequirementBounds, RequirementKind,
    RequirementLedger, RequirementOverflow, RequirementRow, RequirementSource, RequirementStatus,
    RowOutcome, RowOwnership, RowResult, RowSpan, RowWaiver, StoredRow,
};

pub fn decode_ledger(value: &Value) -> RequirementLedger {
    let overflow = object(value, "overflow")
        .map(|o| RequirementOverflow {
            count: number(o, "count").unwrap_or_default(),
            sections: js_strings(o, "sections").unwrap_or_default(),
        })
        .unwrap_or_default();
    RequirementLedger {
        version: number(value, "version").unwrap_or_default(),
        gdd_sha256: string(value, "gddSha256").unwrap_or_default(),
        gdd_revision: number(value, "gddRevision").unwrap_or_default(),
        extracted_at_ms: number(value, "extractedAtMs").unwrap_or_default(),
        rows: list(value, "rows", decode_row).unwrap_or_default(),
        overflow,
        numbering_gaps: list(value, "numberingGaps", |g| NumberingGap {
            series: js(g, "series").unwrap_or_default(),
            missing: js_strings(g, "missing").unwrap_or_default(),
            detail: js(g, "detail").unwrap_or_default(),
        })
        .unwrap_or_default(),
        llm_added: number(value, "llmAdded").unwrap_or_default(),
        model_pass_revision: number(value, "modelPassRevision"),
    }
}

pub fn encode_ledger(ledger: &RequirementLedger) -> Value {
    Obj::new()
        .put("version", ledger.version)
        .put("gddSha256", ledger.gdd_sha256.as_str())
        .put("gddRevision", ledger.gdd_revision)
        .put("extractedAtMs", ledger.extracted_at_ms)
        .put("rows", array(&ledger.rows, encode_row))
        .put(
            "overflow",
            Obj::new()
                .put("count", ledger.overflow.count)
                .put("sections", ledger.overflow.sections.clone())
                .done(),
        )
        .put(
            "numberingGaps",
            array(&ledger.numbering_gaps, |gap| {
                Obj::new()
                    .put("series", gap.series.clone())
                    .put("missing", gap.missing.clone())
                    .put("detail", gap.detail.clone())
                    .done()
            }),
        )
        .put("llmAdded", ledger.llm_added)
        .opt("modelPassRevision", ledger.model_pass_revision)
        .done()
}

/// A kind or status nobody defined reads as one that decides, as the judge takes it.
pub(super) fn decode_row(value: &Value) -> RequirementRow {
    let span = object(value, "span");
    RequirementRow {
        rid: string(value, "rid").unwrap_or_default(),
        encoded: js(value, "encoded").unwrap_or_default(),
        label: js(value, "label"),
        text: js(value, "text").unwrap_or_default(),
        section: js(value, "section").unwrap_or_default(),
        section_path: js_strings(value, "sectionPath"),
        section_number: js(value, "sectionNumber"),
        line: number(value, "line").unwrap_or_default(),
        span: RowSpan {
            start: span.and_then(|s| number(s, "start")).unwrap_or_default(),
            end: span.and_then(|s| number(s, "end")).unwrap_or_default(),
        },
        kind: word(value, "kind", RequirementKind::parse).unwrap_or(RequirementKind::Rule),
        source: word(value, "source", RequirementSource::parse)
            .unwrap_or(RequirementSource::Extracted),
        bounds: object(value, "bounds").and_then(decode_bounds),
        owner: string(value, "owner"),
        ownership: list(value, "ownership", |o| RowOwnership {
            milestone_id: string(o, "milestoneId").unwrap_or_default(),
            reason: word(o, "reason", OwnershipReason::parse)
                .unwrap_or(OwnershipReason::CoveredSection),
            detail: js(o, "detail"),
            at_ms: number(o, "atMs").unwrap_or_default(),
        })
        .unwrap_or_default(),
        status: word(value, "status", RequirementStatus::parse).unwrap_or(RequirementStatus::Open),
        excluded_because: js(value, "excludedBecause"),
        waiver: object(value, "waiver").map(|w| RowWaiver {
            user_id: string(w, "userId").unwrap_or_default(),
            at_ms: number(w, "atMs").unwrap_or_default(),
            reason: js(w, "reason").unwrap_or_default(),
        }),
        checks: list(value, "checks", decode_check).unwrap_or_default(),
        last: object(value, "last").map(decode_result),
        gdd_sha256: string(value, "gddSha256").unwrap_or_default(),
        gdd_revision: number(value, "gddRevision").unwrap_or_default(),
        stored: StoredRow(Some(Box::new(value.clone()))),
    }
}

/// The row as it is written. One that was read is that object with what changed since written
/// into it: unchanged keys keep their value and place, a changed key keeps its place, a new one
/// goes last.
pub(super) fn encode_row(row: &RequirementRow) -> Value {
    let mine = new_row(row);
    let Some(stored) = row.stored.0.as_deref() else {
        return mine;
    };
    let base = new_row(&decode_row(stored));
    if base == mine {
        return stored.clone();
    }
    let (Value::Object(stored), Value::Object(base), Value::Object(mine_keys)) =
        (stored, &base, &mine)
    else {
        return mine;
    };
    let mut out = Object::new();
    for (key, kept) in stored.iter() {
        let (was, now) = (base.get(key.clone()), mine_keys.get(key.clone()));
        if was == now {
            out.insert(key.clone(), kept.clone());
        } else if let Some(now) = now {
            out.insert(key.clone(), changed(kept, was, now));
        }
    }
    for (key, now) in mine_keys.iter() {
        if !stored.contains_key(key.clone()) && base.get(key.clone()) != Some(now) {
            out.insert(key.clone(), now.clone());
        }
    }
    Value::Object(out)
}

/// The object the original has for a row it builds by spreading a fresh one and then taking over
/// `ownership`, `waiver`, the checks and `last` from the row it replaces: those are the old
/// objects, the waiver comes before the result, and what is assigned afterwards goes behind.
pub(crate) fn carried_order(row: &RequirementRow, previous: &RequirementRow) -> StoredRow {
    let written = new_row(row);
    let Some(written) = written.as_object() else {
        return StoredRow::default();
    };
    let (read, base) = (encode_row(previous), new_row(previous));
    let taken = |key: &str, now: &Value| match (read.get(key), base.get(key)) {
        (Some(read), Some(base)) => merge(read, base, now),
        _ => now.clone(),
    };
    let mut out = Object::new();
    for (key, value) in written.iter() {
        if key == "waiver" {
            continue;
        }
        if key == "last" {
            if let Some(waiver) = written.get("waiver") {
                out.insert("waiver", taken("waiver", waiver));
            }
            out.insert("last", taken("last", value));
        } else if key == "ownership" || key == "checks" {
            out.insert(key.clone(), taken(&key.to_string_lossy(), value));
        } else {
            out.insert(key.clone(), value.clone());
        }
    }
    if let Some(waiver) = written.get("waiver")
        && !out.contains_key("waiver")
    {
        out.insert("waiver", taken("waiver", waiver));
    }
    StoredRow(Some(Box::new(Value::Object(out))))
}

/// An object is assigned whole. A list is rebuilt around the elements it had: each stays the
/// object that was read, with what changed written into it.
fn changed(kept: &Value, was: Option<&Value>, now: &Value) -> Value {
    match (kept, was, now) {
        (Value::Array(_), Some(was @ Value::Array(_)), Value::Array(_)) => merge(kept, was, now),
        _ => now.clone(),
    }
}

/// Keeps the row's key order as it now stands. Called after a key is first assigned, so that one
/// assigned later goes behind it, and before, where one [`new_row`] puts later may be unkept.
pub(crate) fn keep_order(row: &mut RequirementRow) {
    row.stored = StoredRow(Some(Box::new(encode_row(row))));
}

/// `delete row[key]`, for a row whose field is still set: a later assignment of the key puts it
/// at the end. The caller clears the field.
pub(crate) fn forget_key(row: &mut RequirementRow, key: &str) {
    keep_order(row);
    if let Some(Value::Object(object)) = row.stored.0.as_deref_mut() {
        object.remove(key);
    }
}

/// The extractor's keys, then what is assigned later: the plan's own exclusion, `owner`, `last` and
/// `waiver`.
fn new_row(row: &RequirementRow) -> Value {
    let prefix = JsString::from(PLAN_EXCLUSION_PREFIX);
    let (by_plan, by_extractor) = row
        .excluded_because
        .clone()
        .map_or((None, None), |because| {
            if because.units().starts_with(prefix.units()) {
                (Some(because), None)
            } else {
                (None, Some(because))
            }
        });
    Obj::new()
        .put("rid", row.rid.as_str())
        .put("encoded", row.encoded.clone())
        .opt("label", row.label.clone())
        .put("text", row.text.clone())
        .put("section", row.section.clone())
        .opt("sectionPath", row.section_path.clone())
        .opt("sectionNumber", row.section_number.clone())
        .put("line", row.line)
        .put(
            "span",
            Obj::new()
                .put("start", row.span.start)
                .put("end", row.span.end)
                .done(),
        )
        .put("kind", row.kind.as_str())
        .put("source", row.source.as_str())
        .opt("bounds", row.bounds.as_ref().map(encode_bounds))
        .put(
            "ownership",
            array(&row.ownership, |o| {
                Obj::new()
                    .put("milestoneId", o.milestone_id.as_str())
                    .put("reason", o.reason.as_str())
                    .opt("detail", o.detail.clone())
                    .put("atMs", o.at_ms)
                    .done()
            }),
        )
        .put("status", row.status.as_str())
        .opt("excludedBecause", by_extractor)
        .put("checks", array(&row.checks, encode_check))
        .put("gddSha256", row.gdd_sha256.as_str())
        .put("gddRevision", row.gdd_revision)
        .opt("excludedBecause", by_plan)
        .opt("owner", row.owner.as_deref())
        .opt("last", row.last.as_ref().map(encode_result))
        .opt(
            "waiver",
            row.waiver.as_ref().map(|w| {
                Obj::new()
                    .put("userId", w.user_id.as_str())
                    .put("atMs", w.at_ms)
                    .put("reason", w.reason.clone())
                    .done()
            }),
        )
        .done()
}

fn decode_bounds(value: &Value) -> Option<RequirementBounds> {
    match string(value, "kind")?.as_str() {
        "exact" => Some(RequirementBounds::Exact {
            value: number(value, "value").unwrap_or_default(),
            tolerance: number(value, "tolerance").unwrap_or_default(),
            unit: js(value, "unit"),
        }),
        "range" => {
            let at = |wanted: &str| {
                value
                    .as_object()
                    .and_then(|o| o.keys().position(|k| *k == wanted))
            };
            Some(RequirementBounds::Range {
                lo: number(value, "lo"),
                hi: number(value, "hi"),
                lo_exclusive: flag(value, "loExclusive"),
                hi_exclusive: flag(value, "hiExclusive"),
                unit: js(value, "unit"),
                hi_first: matches!((at("hi"), at("lo")), (Some(hi), Some(lo)) if hi < lo),
            })
        }
        _ => None,
    }
}

fn encode_bounds(bounds: &RequirementBounds) -> Value {
    match bounds {
        RequirementBounds::Exact {
            value,
            tolerance,
            unit,
        } => Obj::new()
            .put("kind", "exact")
            .put("value", *value)
            .put("tolerance", *tolerance)
            .opt("unit", unit.clone())
            .done(),
        RequirementBounds::Range {
            lo,
            hi,
            lo_exclusive,
            hi_exclusive,
            unit,
            hi_first,
        } => {
            let out = Obj::new().put("kind", "range");
            let out = if *hi_first {
                out.opt("hi", *hi).opt("lo", *lo)
            } else {
                out.opt("lo", *lo).opt("hi", *hi)
            };
            out.opt("loExclusive", *lo_exclusive)
                .opt("hiExclusive", *hi_exclusive)
                .opt("unit", unit.clone())
                .done()
        }
    }
}

fn claim_kind(text: &str) -> Option<ClaimKind> {
    [
        ClaimKind::Fps,
        ClaimKind::BootSeconds,
        ClaimKind::LevelLoadSeconds,
        ClaimKind::SessionSeconds,
        ClaimKind::LevelCount,
    ]
    .into_iter()
    .find(|k| k.as_str() == text)
}

/// A check of a kind nobody defined is still a check that is not a test.
fn decode_check(value: &Value) -> AcceptanceCheckRef {
    match string(value, "kind").as_deref() {
        Some("test") => AcceptanceCheckRef::Test {
            test_name: string(value, "testName").unwrap_or_default(),
            path: string(value, "path").unwrap_or_default(),
            body_sha: string(value, "bodySha").unwrap_or_default(),
            constructs: strings(value, "constructs"),
            superseded_at_ms: number(value, "supersededAtMs"),
            weak: js(value, "weak"),
        },
        Some("claim") => match word(value, "claimKind", claim_kind) {
            Some(claim_kind) => AcceptanceCheckRef::Claim { claim_kind },
            None => AcceptanceCheckRef::Scenario {
                requirement: js(value, "requirement").unwrap_or_default(),
            },
        },
        _ => AcceptanceCheckRef::Scenario {
            requirement: js(value, "requirement").unwrap_or_default(),
        },
    }
}

fn encode_check(check: &AcceptanceCheckRef) -> Value {
    match check {
        AcceptanceCheckRef::Test {
            test_name,
            path,
            body_sha,
            constructs,
            superseded_at_ms,
            weak,
        } => Obj::new()
            .put("kind", "test")
            .put("testName", test_name.as_str())
            .put("path", path.as_str())
            .put("bodySha", body_sha.as_str())
            .opt("constructs", constructs.clone())
            .opt("weak", weak.clone())
            .opt("supersededAtMs", *superseded_at_ms)
            .done(),
        AcceptanceCheckRef::Scenario { requirement } => Obj::new()
            .put("kind", "scenario")
            .put("requirement", requirement.clone())
            .done(),
        AcceptanceCheckRef::Claim { claim_kind } => Obj::new()
            .put("kind", "claim")
            .put("claimKind", claim_kind.as_str())
            .done(),
    }
}

/// An outcome nobody defined is unmeasured, as the judge takes it.
pub(super) fn decode_result(value: &Value) -> RowResult {
    RowResult {
        revision: string(value, "revision").unwrap_or_default(),
        run_id: string(value, "runId"),
        at_ms: number(value, "atMs").unwrap_or_default(),
        outcome: word(value, "outcome", RowOutcome::parse).unwrap_or(RowOutcome::Unmeasured),
        detail: js(value, "detail").unwrap_or_default(),
        compiled_before: flag(value, "compiledBefore"),
        check_sha: string(value, "checkSha"),
        passed_with: string(value, "passedWith"),
    }
}

pub(super) fn encode_result(result: &RowResult) -> Value {
    Obj::new()
        .put("revision", result.revision.as_str())
        .opt("runId", result.run_id.as_deref())
        .put("atMs", result.at_ms)
        .put("outcome", result.outcome.as_str())
        .put("detail", result.detail.clone())
        .opt("compiledBefore", result.compiled_before)
        .opt("checkSha", result.check_sha.as_deref())
        .opt("passedWith", result.passed_with.as_deref())
        .done()
}
