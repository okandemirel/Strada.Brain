//! Cases recorded from the original (`fixtures/sb-acceptance/W6-ACC2/record-verdict.ts`):
//! `cases-verdict.json`, and `heldout-verdict.json` of another seed, recorded after the port
//! matched. `SB_HELD_OUT_VERDICT` names one more. The `verdict` cases of `check.json`
//! are the independent check's.

#![allow(clippy::unwrap_used)]

mod check_acc2;

use std::collections::HashSet;
use std::path::Path;

use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::*;
use sb_acceptance::campaign::types::{generate_campaign_id, parse_milestone_ladder};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, number, to_number};
use sb_values::agents::autonomy::terminal_key::{RunIntegritySource, TerminalKey};
use sb_values::agents::autonomy::terminal_outcome::system_stamps_in;

static NULL: Value = Value::Null;

// ---- reading ----------------------------------------------------------------------------------------
fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or(&[])
}
fn js(v: &Value) -> JsString {
    v.as_str().cloned().unwrap_or_default()
}
fn text(v: &Value) -> String {
    js(v).to_string_lossy()
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
/// The property, when it is there.
fn has<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
}
fn num(v: &Value) -> f64 {
    to_number(v)
}

fn check_ref(v: &Value) -> AcceptanceCheckRef {
    match text(at(v, "kind")).as_str() {
        "scenario" => AcceptanceCheckRef::Scenario {
            requirement: js(at(v, "requirement")),
        },
        "claim" => AcceptanceCheckRef::Claim {
            claim_kind: sb_acceptance::campaign::gdd_claims::ClaimKind::Fps,
        },
        _ => AcceptanceCheckRef::Test {
            test_name: text(at(v, "testName")),
            path: text(at(v, "path")),
            body_sha: text(at(v, "bodySha")),
            constructs: None,
            superseded_at_ms: has(v, "supersededAtMs").map(num),
            weak: has(v, "weak").map(js),
        },
    }
}

fn row_result(v: &Value) -> RowResult {
    RowResult {
        revision: text(at(v, "revision")),
        run_id: has(v, "runId").map(text),
        at_ms: num(at(v, "atMs")),
        // An outcome nobody defined takes the judge's last branch, as `unmeasured` does.
        outcome: RowOutcome::parse(&text(at(v, "outcome"))).unwrap_or(RowOutcome::Unmeasured),
        detail: js(at(v, "detail")),
        compiled_before: has(v, "compiledBefore").map(flag),
        check_sha: None,
        passed_with: None,
    }
}

fn row(v: &Value) -> RequirementRow {
    RequirementRow {
        rid: text(at(v, "rid")),
        encoded: js(at(v, "encoded")),
        label: has(v, "label").map(js),
        text: js(at(v, "text")),
        section: js(at(v, "section")),
        section_path: None,
        section_number: has(v, "sectionNumber").map(js),
        line: num(at(v, "line")),
        span: RowSpan {
            start: 0.0,
            end: 3.0,
        },
        kind: RequirementKind::parse(&text(at(v, "kind"))).unwrap(),
        source: RequirementSource::Extracted,
        bounds: None,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::parse(&text(at(v, "status"))).unwrap(),
        excluded_because: None,
        waiver: None,
        checks: list(at(v, "checks")).iter().map(check_ref).collect(),
        last: has(v, "last").map(row_result),
        gdd_sha256: "s".into(),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

fn writer(v: &Value) -> AcceptanceWriter {
    AcceptanceWriter {
        provider: text(at(v, "provider")),
        model: text(at(v, "model")),
        independence: WriterIndependence::parse(&text(at(v, "independence"))).unwrap(),
    }
}

fn source(v: &Value) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: "m1".into(),
        path: text(at(v, "path")),
        sha256: "f".into(),
        source: "//".into(),
        writer: writer(at(v, "writer")),
        revisions: 1.0,
        tests: list(at(v, "tests"))
            .iter()
            .map(|t| AcceptanceTestRef {
                rid: text(at(t, "rid")),
                test_name: text(at(t, "testName")),
                body_sha: text(at(t, "bodySha")),
                constructs: None,
                writer: has(t, "writer").map(writer),
                check: None,
            })
            .collect(),
    }
}

fn run(v: &Value) -> AcceptanceRunResult {
    AcceptanceRunResult {
        admitted: flag(at(v, "admitted")),
        refusal: has(v, "refusal").map(|r| AcceptanceRefusal {
            kind: AcceptanceRefusalKind::parse(&text(at(r, "kind"))).unwrap(),
            detail: js(at(r, "detail")),
        }),
        run_id: has(v, "runId").map(text),
        revision: text(at(v, "revision")),
        expected: Vec::new(),
        total: None,
        failed_names: list(at(v, "failedNames")).iter().map(js).collect(),
        unattributed: num(at(v, "unattributed")),
        flaky: list(at(v, "flaky")).iter().map(js).collect(),
        acceptance_compile_errors: list(at(v, "acceptanceCompileErrors"))
            .iter()
            .map(|e| AcceptanceCompileError {
                path: js(at(e, "path")),
                line: has(e, "line").map(num),
                code: has(e, "code").map(js),
                message: js(at(e, "message")),
            })
            .collect(),
        tamper: list(at(v, "tamper")).iter().map(text).collect(),
        failures: list(at(v, "failures"))
            .iter()
            .map(|f| AcceptanceFailure {
                name: js(at(f, "name")),
                message: js(at(f, "message")),
            })
            .collect(),
    }
}

fn integrity(v: &Value) -> GreenIntegrity {
    let key = |v: &Value| {
        v.as_str()
            .and_then(|s| TerminalKey::parse(&s.to_string_lossy()))
    };
    GreenIntegrity {
        terminal_keys: list(at(v, "terminalKeys")).iter().filter_map(key).collect(),
        worst: key(at(v, "worst")),
        source: match text(at(v, "source")).as_str() {
            "legacy-stamp" => Some(RunIntegritySource::LegacyStamp),
            _ => Some(RunIntegritySource::Spine),
        },
        worker_models: list(at(v, "workerModels")).iter().map(text).collect(),
        infrastructure_errors: has(v, "infrastructureErrors").map(num),
    }
}

fn green_input(v: &Value) -> GreenInput {
    let gates = at(v, "gates");
    let gate = |name: &str| GateOutcome::parse(&text(at(gates, name)));
    let compile = at(v, "compile");
    let map = |v: &Value| -> Vec<(String, Value)> {
        v.as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.to_string_lossy(), v.clone()))
                    .collect()
            })
            .unwrap_or_default()
    };
    GreenInput {
        milestone_id: text(at(v, "milestoneId")),
        mode: ScopeGateMode::On,
        revision: text(at(v, "revision")),
        compile: CompileMeasure {
            ran: flag(at(compile, "ran")),
            ok: flag(at(compile, "ok")),
            detail: has(compile, "detail").map(js),
        },
        tamper: list(at(v, "tamper")).iter().map(text).collect(),
        own: list(at(v, "own")).iter().map(row).collect(),
        regression: list(at(v, "regression")).iter().map(row).collect(),
        results: map(at(v, "results"))
            .into_iter()
            .map(|(k, v)| (k, row_result(&v)))
            .collect(),
        run: has(v, "run").map(run),
        sources: list(at(v, "sources")).iter().map(source).collect(),
        integrity: has(v, "integrity").map(integrity),
        gates: Gates {
            visual_evidence: gate("visualEvidence"),
            no_work: gate("noWork"),
            art: gate("art"),
            pros_only: gate("prosOnly"),
        },
        prose_failure: flag(at(v, "proseFailure")),
        unbound: has(v, "unbound").map(|u| {
            map(u)
                .into_iter()
                .map(|(k, v)| {
                    (
                        k,
                        Unbound {
                            missing_observable: js(at(&v, "missingObservable")),
                            told: flag(at(&v, "told")),
                        },
                    )
                })
                .collect()
        }),
    }
}

// ---- writing ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn jsv(v: &JsString) -> Value {
    Value::String(v.clone())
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
/// `JSON.stringify` of a number: what is not finite is `null`.
fn json_number(n: f64) -> Value {
    if n.is_finite() {
        number(n)
    } else {
        Value::Null
    }
}

fn judgement(j: &Judgement) -> Value {
    match j {
        Judgement::Green { basis, caveats } => some([
            ("green", Some(Value::Bool(true))),
            ("basis", Some(s(basis.as_str()))),
            ("caveats", Some(arr(caveats, jsv))),
        ]),
        Judgement::NotGreen { state, reasons } => some([
            ("green", Some(Value::Bool(false))),
            ("state", Some(s(state.as_str()))),
            (
                "reasons",
                Some(arr(reasons, |r| {
                    some([
                        ("reasonClass", Some(s(r.reason_class.as_str()))),
                        ("code", Some(s(r.code.as_str()))),
                        ("detail", Some(jsv(&r.detail))),
                        ("rid", r.rid.as_deref().map(s)),
                        ("testName", r.test_name.as_deref().map(s)),
                        ("terminal", r.terminal.map(|t| s(t.as_str()))),
                    ])
                })),
            ),
        ]),
    }
}

fn attribution(a: &RunAttribution) -> Value {
    let tests: Object = a
        .tests
        .iter()
        .map(|(name, t)| {
            (
                name.clone(),
                some([
                    ("outcome", Some(s(t.outcome.as_str()))),
                    ("compiledBefore", t.compiled_before.map(Value::Bool)),
                    ("detail", Some(jsv(&t.detail))),
                ]),
            )
        })
        .collect();
    some([
        ("tests", Some(Value::Object(tests))),
        ("unattributed", Some(json_number(a.unattributed))),
    ])
}

/// The value with `undefined` where the fixture writes it as an object.
fn given(v: &Value) -> Value {
    match v {
        Value::Object(_) if has(v, "$js").is_some_and(|name| text(name) == "undefined") => {
            Value::Undefined
        }
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), given(v)))
                .collect::<Object>(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(given).collect()),
        other => other.clone(),
    }
}

fn ladder(value: &Value) -> Value {
    match parse_milestone_ladder(given(value)) {
        Ok(l) => some([(
            "ok",
            Some(some([
                (
                    "milestones",
                    Some(arr(&l.milestones, |m| {
                        some([
                            ("title", Some(jsv(&m.title))),
                            ("prompt", Some(jsv(&m.prompt))),
                            ("coveredSections", Some(arr(&m.covered_sections, jsv))),
                            ("deliverables", Some(arr(&m.deliverables, jsv))),
                        ])
                    })),
                ),
                ("excluded", Some(arr(&l.excluded, jsv))),
            ])),
        )]),
        Err(issues) => some([("error", Some(s(&issues.message())))]),
    }
}

fn answer(case: &Case) -> Value {
    let input = &case.input;
    let arg = |i: usize| list(input).get(i).unwrap_or(&NULL);
    match case.op.as_str() {
        "judge" => judgement(&judge_milestone(&green_input(arg(0)))),
        "attribute" => {
            let expected: Vec<ExpectedAcceptanceTest> = list(arg(1))
                .iter()
                .map(|t| ExpectedAcceptanceTest {
                    test_name: js(at(t, "testName")),
                    path: js(at(t, "path")),
                })
                .collect();
            let before: HashSet<JsString> = list(arg(2)).iter().map(js).collect();
            attribution(&attribute_run(&run(arg(0)), &expected, &before))
        }
        "closes" => Value::Bool(closes_by_ledger(&row(arg(0)), &text(arg(1)))),
        "decides" => Value::Bool(row_decides(&row(arg(0)))),
        "legacy" => {
            let tip = arg(0).as_str().cloned();
            let i = legacy_run_integrity(tip.as_ref(), |t| system_stamps_in(Some(t)));
            some([
                (
                    "terminalKeys",
                    Some(arr(&i.terminal_keys, |k| s(k.as_str()))),
                ),
                ("worst", Some(s(i.worst.as_str()))),
                ("source", Some(s(i.source.as_str()))),
                ("workerModels", Some(Value::Array(Vec::new()))),
            ])
        }
        "class" => terminal_reason_class(TerminalKey::parse(&text(arg(0))).unwrap())
            .map_or(Value::Null, |c| s(c.as_str())),
        "model" => s(&model_id(&text(arg(0)))),
        "path" => Value::Bool(same_path(js(arg(0)), js(arg(1)))),
        "name" => Value::Bool(is_acceptance_test_name(&text(arg(0)))),
        "ladder" => ladder(arg(0)),
        "id" => {
            let random = num(arg(1));
            s(&generate_campaign_id(num(arg(0)), || random))
        }
        other => panic!("unknown op {other}"),
    }
}

/// Each file on a thread of its own: the campaign counter starts over, as the recorder's did.
fn replay(path: &Path) {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            sb_replay::assert_replay(path, |case| Outcome::ok(answer(case)));
        });
    });
}

#[test]
fn recorded_cases_replay_equal() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-acceptance/W6-ACC2"
    );
    replay(&Path::new(dir).join("cases-verdict.json"));
    let held = Path::new(dir).join("heldout-verdict.json");
    if sb_replay::exists(&held) {
        replay(&held);
    }
    if let Ok(more) = std::env::var("SB_HELD_OUT_VERDICT") {
        replay(Path::new(&more));
    }
}

#[test]
fn the_independent_checks_verdict_cases() {
    std::thread::scope(|scope| {
        scope.spawn(|| check_acc2::replay("verdict ", |case| Outcome::ok(answer(case))));
    });
}
