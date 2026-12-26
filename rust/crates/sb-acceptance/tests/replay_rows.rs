//! Cases recorded from the original (`fixtures/sb-acceptance/W6-ACC2/record-rows.ts`):
//! `cases-rows.json`, and `heldout-rows.json` of another seed, recorded after the port matched.
//! `SB_HELD_OUT_ROWS` names one more. The `rows` cases of `check.json` are the independent check's.

#![allow(clippy::unwrap_used)]

mod check_acc2;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_acceptance::campaign::requirement_rows::*;
use sb_acceptance::campaign::scope_types::{
    OwnershipReason, RequirementBounds, RequirementKind, RequirementRow, RequirementSource,
    RequirementStatus, RowOwnership, RowSpan,
};
use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_replay::{Case, Outcome, number, to_number};

static NULL: Value = Value::Null;

// ---- values ----------------------------------------------------------------------------------------
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn s(v: &str) -> Value {
    Value::from(v)
}
fn arr<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}
/// An object of the properties that are there.
fn some<const N: usize>(pairs: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .filter_map(|(k, v)| Some((JsString::from(k), v?)))
            .collect::<Object>(),
    )
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn whole(v: &Value) -> JsString {
    v.as_str().unwrap().clone()
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn maybe_number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).map(to_number)
}
fn texts(v: &Value) -> Vec<JsString> {
    list(v).iter().map(whole).collect()
}

// ---- the port's values ------------------------------------------------------------------------------
fn bounds(b: &RequirementBounds) -> Value {
    match b {
        RequirementBounds::Exact {
            value,
            tolerance,
            unit,
        } => some([
            ("kind", Some(s("exact"))),
            ("value", Some(number(*value))),
            ("tolerance", Some(number(*tolerance))),
            ("unit", unit.as_ref().map(js)),
        ]),
        RequirementBounds::Range {
            lo,
            hi,
            lo_exclusive,
            hi_exclusive,
            unit,
            hi_first,
        } => some([
            ("kind", Some(s("range"))),
            if *hi_first {
                ("hi", hi.map(number))
            } else {
                ("lo", lo.map(number))
            },
            if *hi_first {
                ("lo", lo.map(number))
            } else {
                ("hi", hi.map(number))
            },
            ("loExclusive", lo_exclusive.map(Value::Bool)),
            ("hiExclusive", hi_exclusive.map(Value::Bool)),
            ("unit", unit.as_ref().map(js)),
        ]),
    }
}

fn row(r: &RequirementRow) -> Value {
    some([
        ("rid", Some(s(&r.rid))),
        ("encoded", Some(js(&r.encoded))),
        ("label", r.label.as_ref().map(js)),
        ("text", Some(js(&r.text))),
        ("section", Some(js(&r.section))),
        ("sectionPath", r.section_path.as_ref().map(|p| arr(p, js))),
        ("sectionNumber", r.section_number.as_ref().map(js)),
        ("line", Some(number(r.line))),
        (
            "span",
            Some(some([
                ("start", Some(number(r.span.start))),
                ("end", Some(number(r.span.end))),
            ])),
        ),
        ("kind", Some(s(r.kind.as_str()))),
        ("source", Some(s(r.source.as_str()))),
        ("bounds", r.bounds.as_ref().map(bounds)),
        ("owner", r.owner.as_deref().map(s)),
        (
            "ownership",
            Some(arr(&r.ownership, |o| {
                some([
                    ("milestoneId", Some(s(&o.milestone_id))),
                    ("reason", Some(s(o.reason.as_str()))),
                    ("detail", o.detail.as_ref().map(js)),
                    ("atMs", Some(number(o.at_ms))),
                ])
            })),
        ),
        ("status", Some(s(r.status.as_str()))),
        ("excludedBecause", r.excluded_because.as_ref().map(js)),
        ("checks", Some(arr(&r.checks, |_| Value::Null))),
        ("gddSha256", Some(s(&r.gdd_sha256))),
        ("gddRevision", Some(number(r.gdd_revision))),
    ])
}

fn rows(rows: &[RequirementRow]) -> Value {
    arr(rows, row)
}

/// A row after `assignOwners`: the original spreads the row and adds what it did not hold, so
/// `owner`, and an `excludedBecause` the plan gave, come last. The struct keeps no key order.
fn assigned(r: &RequirementRow) -> Value {
    let row = row(r);
    let Value::Object(object) = &row else {
        unreachable!("a row is an object")
    };
    // An aspiration row already holds the property, and keeps its place.
    let planned = r.kind != RequirementKind::Aspiration
        && r.excluded_because
            .as_ref()
            .is_some_and(|b| b.to_string_lossy().starts_with(PLAN_EXCLUSION_PREFIX));
    let appended = |key: &JsString| {
        let name = key.to_string_lossy();
        name == "owner" || planned && name == "excludedBecause"
    };
    let (last, first): (Vec<_>, Vec<_>) = object
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .partition(|(k, _)| appended(k));
    Value::Object(first.into_iter().chain(last).collect::<Object>())
}

fn overflow(o: &sb_acceptance::campaign::scope_types::RequirementOverflow) -> Value {
    some([
        ("count", Some(number(o.count))),
        ("sections", Some(arr(&o.sections, js))),
    ])
}

fn gaps(gaps: &[sb_acceptance::campaign::scope_types::NumberingGap]) -> Value {
    arr(gaps, |g| {
        some([
            ("series", Some(js(&g.series))),
            ("missing", Some(arr(&g.missing, js))),
            ("detail", Some(js(&g.detail))),
        ])
    })
}

fn extracted(e: &ExtractedRequirements) -> Value {
    some([
        ("rows", Some(rows(&e.rows))),
        ("overflow", Some(overflow(&e.overflow))),
        ("numberingGaps", Some(gaps(&e.numbering_gaps))),
    ])
}

fn rejected(r: &[AddOnlyRejection]) -> Value {
    arr(r, |r| {
        some([
            ("quote", Some(js(&r.quote))),
            ("reason", Some(js(&r.reason))),
        ])
    })
}

// ---- the recorded arguments ------------------------------------------------------------------------
fn options(v: &Value) -> ExtractOptions {
    ExtractOptions {
        gdd_sha256: v.get("gddSha256").map(text).unwrap_or_default(),
        gdd_revision: maybe_number(v, "gddRevision").unwrap_or_default(),
        max_rows: maybe_number(v, "maxRows"),
        per_section: maybe_number(v, "perSection"),
        ..ExtractOptions::default()
    }
}

fn earlier(v: &Value) -> Result<Vec<RequirementRow>, JsError> {
    Ok(extract_requirement_rows(&whole(field(v, "text")), &options(field(v, "options")))?.rows)
}

fn outcome(result: Result<Value, JsError>) -> Outcome {
    match result {
        Ok(value) => Outcome::Ok(value),
        Err(e) => Outcome::error(format!("{:?}", e.kind), e.message),
    }
}

fn source(name: &str) -> RequirementSource {
    RequirementSource::parse(name).unwrap()
}

/// A row as a stored ledger holds it; it may lack what a later version added.
fn stored(v: &Value) -> RequirementRow {
    let maybe = |key: &str| v.get(key).map(whole);
    let flag = |b: &Value, key: &str| b.get(key).and_then(Value::as_bool);
    RequirementRow {
        rid: text(field(v, "rid")),
        encoded: whole(field(v, "encoded")),
        label: maybe("label"),
        text: whole(field(v, "text")),
        section: whole(field(v, "section")),
        section_path: v.get("sectionPath").map(texts),
        section_number: maybe("sectionNumber"),
        line: to_number(field(v, "line")),
        span: RowSpan {
            start: to_number(field(field(v, "span"), "start")),
            end: to_number(field(field(v, "span"), "end")),
        },
        kind: RequirementKind::parse(&text(field(v, "kind"))).unwrap(),
        source: source(&text(field(v, "source"))),
        bounds: v
            .get("bounds")
            .map(|b| match text(field(b, "kind")).as_str() {
                "exact" => RequirementBounds::Exact {
                    value: to_number(field(b, "value")),
                    tolerance: to_number(field(b, "tolerance")),
                    unit: b.get("unit").map(whole),
                },
                _ => RequirementBounds::Range {
                    lo: maybe_number(b, "lo"),
                    hi: maybe_number(b, "hi"),
                    lo_exclusive: flag(b, "loExclusive"),
                    hi_exclusive: flag(b, "hiExclusive"),
                    unit: b.get("unit").map(whole),
                    hi_first: false,
                },
            }),
        owner: v.get("owner").map(text),
        ownership: list(field(v, "ownership"))
            .iter()
            .map(|o| RowOwnership {
                milestone_id: text(field(o, "milestoneId")),
                reason: OwnershipReason::parse(&text(field(o, "reason"))).unwrap(),
                detail: o.get("detail").map(whole),
                at_ms: to_number(field(o, "atMs")),
            })
            .collect(),
        status: RequirementStatus::parse(&text(field(v, "status"))).unwrap(),
        excluded_because: maybe("excludedBecause"),
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: text(field(v, "gddSha256")),
        gdd_revision: to_number(field(v, "gddRevision")),
        stored: Default::default(),
    }
}

/// Every object's keys sorted, as the recorder of stored rows left them.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        Value::Object(object) => {
            let mut pairs: Vec<_> = object.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
            pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(pairs.into_iter().collect::<Object>())
        }
        other => other.clone(),
    }
}

/// The cases that hand over their rows: `[text, quotes or replies, rows, options]`, and for the
/// owners `[rows, milestones, options]`.
fn run_stored(case: &Case) -> Outcome {
    let input = list(&case.input);
    let rows = |i: usize| list(&input[i]).iter().map(stored).collect::<Vec<_>>();
    let result = match case.op.as_str() {
        "stored-quotes" => quotes(&input[0], &input[1], &rows(2), &input[3]),
        "stored-add" => add(rows(2), &input[0], &input[1], &input[3]).map(|got| {
            let asks = arr(list(field(&got, "asks")), |a| field(a, "user").clone());
            some([("result", got.get("result").cloned()), ("asks", Some(asks))])
        }),
        "stored-assign" => assign(&rows(0), &input[1], &input[2]),
        _ => return run(case),
    };
    outcome(result.map(|v| sorted(&v)))
}

fn quotes(
    text: &Value,
    quotes: &Value,
    before: &[RequirementRow],
    given: &Value,
) -> Result<Value, JsError> {
    let options = RowsFromQuotesOptions {
        gdd_sha256: self::text(field(given, "gddSha256")),
        gdd_revision: to_number(field(given, "gddRevision")),
        source: source(&self::text(field(given, "source"))),
    };
    rows_from_quotes(&whole(text), &texts(quotes), before, &options).map(|q| {
        some([
            ("added", Some(rows(&q.added))),
            ("rejected", Some(rejected(&q.rejected))),
        ])
    })
}

fn add(
    before: Vec<RequirementRow>,
    text: &Value,
    replies: &Value,
    given: &Value,
) -> Result<Value, JsError> {
    let text = whole(text);
    let replies: Vec<Option<JsString>> =
        list(replies).iter().map(|r| r.as_str().cloned()).collect();
    let options = AddOnlyOptions {
        gdd_sha256: self::text(field(given, "gddSha256")),
        gdd_revision: to_number(field(given, "gddRevision")),
        chunk_chars: maybe_number(given, "chunkChars"),
        max_chunks: maybe_number(given, "maxChunks"),
    };
    let asks = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&asks);
    let ask: CompleteText = Rc::new(move |system, user| {
        let mut seen = seen.borrow_mut();
        let answer = replies[seen.len() % replies.len()].clone();
        seen.push((system.to_owned(), user));
        Box::pin(async move { answer.ok_or_else(|| AppError::new("provider down")) })
    });
    let result = sb_rt::run(async move {
        Rc::new(sb_rt::start(propose_rows_add_only(text, ask, before, options)).await)
    })
    .unwrap()
    .as_ref()
    .clone()?;
    let result = some([
        ("rows", Some(rows(&result.rows))),
        ("added", Some(rows(&result.added))),
        ("rejected", Some(rejected(&result.rejected))),
        ("calls", Some(number(result.calls as f64))),
        ("failedCalls", Some(number(result.failed_calls as f64))),
    ]);
    let asks = arr(&asks.borrow(), |(system, user)| {
        some([("system", Some(s(system))), ("user", Some(js(user)))])
    });
    Ok(some([("result", Some(result)), ("asks", Some(asks))]))
}

fn changed(input: &[Value]) -> Result<Vec<RequirementRow>, JsError> {
    let mut before = earlier(&input[0])?;
    for (row, change) in before.iter_mut().zip(list(&input[1])) {
        if let Some(status) = change.get("status") {
            row.status = RequirementStatus::parse(&text(status)).unwrap();
        }
        if let Some(owner) = change.get("owner") {
            row.owner = Some(text(owner));
        }
    }
    Ok(before)
}

fn assign(before: &[RequirementRow], milestones: &Value, given: &Value) -> Result<Value, JsError> {
    let milestones: Vec<OwnerCandidate> = list(milestones)
        .iter()
        .map(|m| OwnerCandidate {
            id: text(field(m, "id")),
            covered_sections: m.get("coveredSections").map(texts),
            prompt: m.get("prompt").map(whole),
        })
        .collect();
    let options = AssignOptions {
        excluded: given.get("excluded").map(texts).unwrap_or_default(),
        final_id: given.get("finalId").map(text),
        at_ms: to_number(field(given, "atMs")),
    };
    let result = assign_owners(before, &milestones, &options)?;
    let strings = |v: &[String]| arr(v, |id| s(id));
    Ok(some([
        ("rows", Some(arr(&result.rows, assigned))),
        (
            "byMilestone",
            Some(arr(&result.by_milestone, |(id, rids)| {
                Value::Array(vec![s(id), strings(rids)])
            })),
        ),
        ("queued", Some(strings(&result.queued))),
        ("excluded", Some(strings(&result.excluded))),
    ]))
}

fn run(case: &Case) -> Outcome {
    let input = list(&case.input);
    outcome(match case.op.as_str() {
        "extract" => {
            extract_requirement_rows(&whole(&input[0]), &options(&input[1])).map(|e| extracted(&e))
        }
        "revise" => earlier(&input[0]).and_then(|previous| {
            let options = ExtractOptions {
                previous,
                proven: list(&input[3]).iter().map(text).collect(),
                ..options(&input[2])
            };
            extract_requirement_rows(&whole(&input[1]), &options).map(|e| extracted(&e))
        }),
        "ledger" => {
            let gdd = input[0].get("gddText").map(whole);
            let sha = input[0].get("gddSha256").map(text);
            let campaign = ApprovedDocument {
                gdd_text: gdd.as_ref(),
                gdd_sha256: sha.as_deref(),
                gdd_revision: maybe_number(&input[0], "gddRevision"),
            };
            requirement_ledger_from(
                campaign,
                to_number(field(&input[1], "atMs")),
                options(&input[1]),
            )
            .map(|ledger| {
                ledger.map_or(Value::Null, |l| {
                    some([
                        ("version", Some(number(l.version))),
                        ("gddSha256", Some(s(&l.gdd_sha256))),
                        ("gddRevision", Some(number(l.gdd_revision))),
                        ("extractedAtMs", Some(number(l.extracted_at_ms))),
                        ("rows", Some(rows(&l.rows))),
                        ("overflow", Some(overflow(&l.overflow))),
                        ("numberingGaps", Some(gaps(&l.numbering_gaps))),
                        ("llmAdded", Some(number(l.llm_added))),
                    ])
                })
            })
        }
        "quotes" => {
            earlier(&input[0]).and_then(|before| quotes(&input[1], &input[2], &before, &input[3]))
        }
        "add" => earlier(&input[0]).and_then(|before| add(before, &input[1], &input[2], &input[3])),
        "assign" => changed(input).and_then(|before| assign(&before, &input[2], &input[3])),
        "planned" => Ok(Value::Bool(is_planned_milestone(&text(&input[0])))),
        other => panic!("unknown op {other}"),
    })
}

fn replay(path: &Path) {
    let cases = sb_replay::load(path).unwrap();
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}

fn fixture(name: &str) {
    replay(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-acceptance/W6-ACC2")
            .join(name),
    );
}

#[test]
fn recorded_rows_cases() {
    fixture("cases-rows.json");
}

#[test]
fn held_out_rows_cases() {
    fixture("heldout-rows.json");
}

#[test]
fn named_held_out_rows_cases() {
    if let Some(path) = std::env::var_os("SB_HELD_OUT_ROWS") {
        replay(Path::new(&path));
    }
}

#[test]
fn the_independent_checks_rows_cases() {
    check_acc2::replay("rows ", run_stored);
}
