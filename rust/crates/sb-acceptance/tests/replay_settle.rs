//! Cases recorded from the originals of `acceptance-prompt.ts`, `scope-settle.ts` and
//! `playmode-run.ts` (`fixtures/sb-acceptance/W6-ACC3/record-settle.ts`): `cases-settle.json`,
//! and `heldout-settle.json` of another seed, recorded after the port matched.
//! `SB_HELD_OUT_SETTLE` names one more.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sb_acceptance::campaign::acceptance_prompt::*;
use sb_acceptance::campaign::model::*;
use sb_acceptance::campaign::playmode_run::*;
use sb_acceptance::campaign::scope_settle::*;
use sb_acceptance::campaign::scope_types::*;
use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir, number, to_number};
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, RunIntegritySource, TerminalKey};

/// The clock the recorder pinned.
const NOW: f64 = 1_800_000_000_000.0;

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
fn some<T>(v: &Value, key: &str, read: impl Fn(&Value) -> T) -> Option<T> {
    v.get(key).filter(|x| !matches!(x, Value::Null)).map(read)
}
fn strings(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}
fn words(v: &Value) -> Vec<JsString> {
    list(v).iter().map(js).collect()
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap()
}
fn key(v: &Value) -> TerminalKey {
    TerminalKey::parse(&text(v)).unwrap()
}
fn mode(v: &Value) -> ScopeGateMode {
    parse_scope_gate_mode(Some(&text(v))).mode
}

fn check_ref(v: &Value) -> AcceptanceCheckRef {
    match text(at(v, "kind")).as_str() {
        "scenario" => AcceptanceCheckRef::Scenario {
            requirement: js(at(v, "requirement")),
        },
        _ => AcceptanceCheckRef::Test {
            test_name: text(at(v, "testName")),
            path: text(at(v, "path")),
            body_sha: text(at(v, "bodySha")),
            constructs: None,
            superseded_at_ms: some(v, "supersededAtMs", to_number),
            weak: None,
        },
    }
}

fn row(v: &Value) -> RequirementRow {
    RequirementRow {
        rid: text(at(v, "rid")),
        encoded: js(at(v, "encoded")),
        label: some(v, "label", js),
        text: js(at(v, "text")),
        section: js(at(v, "section")),
        section_path: None,
        section_number: None,
        line: to_number(at(v, "line")),
        span: RowSpan {
            start: to_number(at(at(v, "span"), "start")),
            end: to_number(at(at(v, "span"), "end")),
        },
        kind: RequirementKind::parse(&text(at(v, "kind"))).unwrap(),
        source: RequirementSource::Extracted,
        bounds: None,
        owner: some(v, "owner", text),
        ownership: Vec::new(),
        status: RequirementStatus::parse(&text(at(v, "status"))).unwrap(),
        excluded_because: None,
        waiver: None,
        checks: list(at(v, "checks")).iter().map(check_ref).collect(),
        last: some(v, "last", |last| RowResult {
            revision: text(at(last, "revision")),
            run_id: None,
            at_ms: to_number(at(last, "atMs")),
            outcome: RowOutcome::parse(&text(at(last, "outcome"))).unwrap(),
            detail: js(at(last, "detail")),
            compiled_before: None,
            check_sha: None,
            passed_with: None,
        }),
        gdd_sha256: "sha".into(),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

fn rows(v: &Value) -> Vec<RequirementRow> {
    list(v).iter().map(row).collect()
}

fn ledger(v: &Value) -> RequirementLedger {
    RequirementLedger {
        version: 1.0,
        gdd_sha256: "sha".into(),
        gdd_revision: 1.0,
        extracted_at_ms: 1.0,
        rows: rows(at(v, "rows")),
        overflow: RequirementOverflow::default(),
        numbering_gaps: Vec::new(),
        llm_added: 0.0,
        model_pass_revision: None,
    }
}

fn reason(v: &Value) -> GreenReason {
    GreenReason {
        reason_class: ReasonClass::parse(&text(at(v, "reasonClass"))).unwrap(),
        code: GreenReasonCode::parse(&text(at(v, "code"))).unwrap(),
        detail: js(at(v, "detail")),
        rid: some(v, "rid", text),
        test_name: some(v, "testName", text),
        terminal: some(v, "terminal", key),
    }
}

fn reasons(v: &Value) -> Vec<GreenReason> {
    list(v).iter().map(reason).collect()
}

fn state(v: &Value) -> ReasonClass {
    ReasonClass::parse(&text(v)).unwrap()
}

fn judgement(v: &Value) -> Judgement {
    if flag(at(v, "green")) {
        Judgement::Green {
            basis: GreenBasis::Proven,
            caveats: Vec::new(),
        }
    } else {
        Judgement::NotGreen {
            state: state(at(v, "state")),
            reasons: reasons(at(v, "reasons")),
        }
    }
}

fn milestone(v: &Value) -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec {
            id: text(at(v, "id")),
            requirement_ids: some(v, "requirementIds", strings),
            ..Default::default()
        },
        status: MilestoneStatus::Pending,
        evidence: AttemptEvidence {
            prompted_requirement_ids: some(v, "promptedRequirementIds", strings),
            scope_verdict: some(v, "scopeVerdict", |verdict| ScopeVerdictRecord {
                green: false,
                state: Some(ReasonClass::Red),
                basis: None,
                revision: "r".into(),
                run_id: None,
                reasons: reasons(at(verdict, "reasons")),
                caveats: None,
                at_ms: 1.0,
                mode: ScopeGateMode::On,
            }),
            ..Default::default()
        },
        budgets: GateBudgets::default(),
        stored: Default::default(),
    }
}

fn worker_record(v: &Value) -> WorkerRunRecord {
    WorkerRunRecord {
        found: flag(at(v, "found")),
        stamp_missing: some(v, "stampMissing", flag),
        red_only_by_failures: some(v, "redOnlyByFailures", flag),
        total: some(v, "total", to_number),
        failed: some(v, "failed", to_number),
        failed_names: some(v, "failedNames", words),
    }
}

fn prose(v: &Value) -> TaskTestVerdict {
    TaskTestVerdict {
        detail: js(at(v, "detail")),
        failed_tests: some(v, "failedTests", strings),
        failed_tests_omitted: some(v, "failedTestsOmitted", to_number),
        ..Default::default()
    }
}

fn integrity(v: &Value) -> TaskRunIntegrity {
    TaskRunIntegrity {
        run: RunIntegrity {
            terminal_keys: list(at(v, "terminalKeys")).iter().map(key).collect(),
            worst: key(at(v, "worst")),
            source: if text(at(v, "source")) == "spine" {
                RunIntegritySource::Spine
            } else {
                RunIntegritySource::LegacyStamp
            },
            worker_models: strings(at(v, "workerModels")),
            nodes: some(v, "nodes", to_number),
            unverified_nodes: some(v, "unverifiedNodes", to_number),
        },
        infrastructure_errors: some(v, "infrastructureErrors", to_number),
    }
}

fn evidence(v: &Value) -> PlaymodeRunEvidence {
    PlaymodeRunEvidence {
        found: flag(at(v, "found")),
        total: some(v, "total", to_number),
        passed: some(v, "passed", to_number),
        failed: some(v, "failed", to_number),
        skipped: some(v, "skipped", to_number),
        ..Default::default()
    }
}

// ---- writing ----------------------------------------------------------------------------------------
/// An object of the properties that are there.
fn obj(fields: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect::<Object>(),
    )
}
fn arr(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}
fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}
fn b(value: bool) -> Option<Value> {
    Some(Value::Bool(value))
}
fn names(list: &[String]) -> Value {
    arr(list.iter().map(|x| s(x.as_str())))
}
fn rids(rows: &[RequirementRow]) -> Value {
    arr(rows.iter().map(|r| s(r.rid.as_str())))
}

fn run_evidence(e: &PlaymodeRunEvidence) -> Value {
    let flag = |v: Option<bool>| v.map(Value::Bool);
    let count = |v: Option<f64>| v.map(Value::Number);
    let word = |v: &Option<JsString>| v.clone().map(Value::String);
    obj(vec![
        ("green", flag(e.green)),
        ("redOnlyByFailures", flag(e.red_only_by_failures)),
        ("found", b(e.found)),
        ("stale", flag(e.stale)),
        ("malformed", flag(e.malformed)),
        ("stampMissing", flag(e.stamp_missing)),
        ("runId", word(&e.run_id)),
        ("total", count(e.total)),
        ("passed", count(e.passed)),
        ("failed", count(e.failed)),
        ("skipped", count(e.skipped)),
        (
            "failedNames",
            e.failed_names
                .as_ref()
                .map(|n| arr(n.iter().cloned().map(Value::String))),
        ),
        ("unfiltered", flag(e.unfiltered)),
        ("filter", word(&e.filter)),
        ("measuredAt", word(&e.measured_at)),
        ("detail", word(&e.detail)),
    ])
}

fn integrity_value(i: &TaskRunIntegrity) -> Value {
    let run = &i.run;
    obj(vec![
        (
            "terminalKeys",
            Some(arr(run.terminal_keys.iter().map(|k| s(k.as_str())))),
        ),
        ("worst", Some(s(run.worst.as_str()))),
        ("source", Some(s(run.source.as_str()))),
        ("workerModels", Some(names(&run.worker_models))),
        (
            "infrastructureErrors",
            i.infrastructure_errors.map(Value::Number),
        ),
        ("nodes", run.nodes.map(Value::Number)),
        ("unverifiedNodes", run.unverified_nodes.map(Value::Number)),
    ])
}

fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(o) => {
            let mut keys: Vec<(&JsString, &Value)> = o.iter().collect();
            keys.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(
                keys.into_iter()
                    .map(|(k, v)| (k.clone(), sorted(v)))
                    .collect::<Object>(),
            )
        }
        Value::Array(items) => arr(items.iter().map(sorted)),
        other => other.clone(),
    }
}

/// The record of a `read` case, in a project of its own.
fn read(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let path = PathBuf::from(dir.join(PLAYMODE_RUN_RECORD_REL));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = some(input, "bytes", |v| {
        list(v)
            .iter()
            .map(|n| to_number(n) as u8)
            .collect::<Vec<u8>>()
    });
    let body = bytes.or_else(|| some(input, "body", |v| text(v).into_bytes()));
    let there = if input.get("dir").is_some() {
        std::fs::create_dir(&path).unwrap();
        true
    } else if let Some(body) = body {
        std::fs::write(&path, body).unwrap();
        true
    } else {
        false
    };
    // A folder is not a record whatever its time, and Windows does not open one to set it.
    if there && input.get("dir").is_none() {
        set_mtime(&path, to_number(at(input, "mtimeS")) as u64);
    }
    let expect = some(input, "expect", text);
    run_evidence(&read_playmode_run(
        &root,
        to_number(at(input, "sinceMs")),
        expect.as_deref(),
        NOW,
    ))
}

fn set_mtime(path: &Path, seconds: u64) {
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

// ---- the calls --------------------------------------------------------------------------------------
fn dispatch(case: &Case) -> Value {
    let input = &case.input;
    let get = |k: &str| at(input, k);
    let settled = || some(input, "text", js);
    match case.op.as_str() {
        "show" => {
            let (ledger, m) = (ledger(get("ledger")), milestone(get("milestone")));
            obj(vec![
                ("show", Some(rids(&rows_to_show_for(&ledger, &m)))),
                ("judged", Some(rids(&rows_judged_for(&ledger, &m)))),
                ("awaiting", Some(rids(&rows_awaiting_prompt(&ledger, &m)))),
                (
                    "unbound",
                    Some(arr(unbound_rows_of(&m).into_iter().map(|(rid, why)| {
                        arr([s(rid.as_str()), Value::String(why)])
                    }))),
                ),
            ])
        }
        "prompted" => {
            let ledger = some(input, "ledger", ledger);
            names(&prompted_requirement_ids(
                ledger.as_ref(),
                &milestone(get("milestone")),
                mode(get("mode")),
            ))
        }
        "block" => {
            let rows = rows(get("rows"));
            let gdd = some(input, "gddPath", text);
            let unbound: Vec<(String, JsString)> = list(get("unbound"))
                .iter()
                .map(|pair| (text(&list(pair)[0]), js(&list(pair)[1])))
                .collect();
            Value::String(acceptance_block(&AcceptanceBlockInput {
                mode: mode(get("mode")),
                rows: &rows,
                gdd_path: gdd.as_deref(),
                unbound: &unbound,
                max_chars: some(input, "maxChars", to_number),
            }))
        }
        "promptFor" => {
            let ledger = some(input, "ledger", ledger);
            let gdd = some(input, "gddPath", text);
            Value::String(acceptance_prompt_for(
                ledger.as_ref(),
                gdd.as_deref(),
                &milestone(get("milestone")),
                mode(get("mode")),
            ))
        }
        "failsOnly" => Value::Bool(fails_only_on_acceptance(
            some(input, "names", words).as_deref(),
            some(input, "omitted", to_number),
        )),
        "recordOnly" => Value::Bool(record_fails_only_on_acceptance(
            some(input, "record", worker_record).as_ref(),
        )),
        "proseOnly" => Value::Bool(prose_fails_only_on_acceptance(
            some(input, "prose", prose).as_ref(),
            some(input, "record", worker_record).as_ref(),
        )),
        "lost" => Value::Bool(publication_lost(settled().as_ref())),
        "ending" => {
            let carried = some(input, "integrity", integrity);
            let text = settled();
            obj(vec![
                (
                    "infrastructureOnly",
                    b(infrastructure_only(carried.as_ref(), text.as_ref())),
                ),
                (
                    "outage",
                    b(ended_on_outage(carried.as_ref().map(|i| &i.run))),
                ),
                (
                    "worker",
                    Some(
                        worker_integrity(carried, text.as_ref())
                            .map_or(Value::Null, |i| integrity_value(&i)),
                    ),
                ),
            ])
        }
        "faultClass" => s(writer_fault_class(
            AcceptanceWriteFaultCause::parse(&text(get("cause"))).unwrap(),
        )
        .as_str()),
        "parse" => {
            let disputes = parse_worker_lines(some(input, "output", js).as_ref());
            obj(vec![(
                "disputes",
                Some(arr(disputes.into_iter().map(|d| {
                    obj(vec![
                        ("reason", Some(Value::String(d.reason))),
                        ("target", Some(Value::String(d.target))),
                    ])
                }))),
            )])
        }
        "split" => {
            let split = time_box_split(&rows(get("rows")));
            let keys = |rows: &[RequirementRow]| {
                arr(rows
                    .iter()
                    .map(|r| arr([s(r.rid.as_str()), number(r.span.start), number(r.line)])))
            };
            obj(vec![
                ("kept", Some(keys(&split.kept))),
                ("moved", Some(keys(&split.moved))),
            ])
        }
        "next" => {
            let budgets = get("budgets");
            let action = next_scope_action(
                &judgement(get("judgement")),
                ScopeBudgets {
                    bounces: to_number(at(budgets, "bounces")),
                    max_bounces: to_number(at(budgets, "maxBounces")),
                    resubmits: to_number(at(budgets, "resubmits")),
                },
            );
            let (kind, count, why) = match action {
                ScopeAction::Advance => ("advance", None, None),
                ScopeAction::Bounce { count_attempt } => ("bounce", b(count_attempt), None),
                ScopeAction::Outage => ("outage", None, None),
                ScopeAction::ResubmitUncharged { why } => (
                    "resubmit-uncharged",
                    None,
                    Some(s(match why {
                        ResubmitWhy::Unbound => "unbound",
                        ResubmitWhy::Unmeasurable => "unmeasurable",
                    })),
                ),
                ScopeAction::Park => ("park", None, None),
            };
            obj(vec![
                ("kind", Some(s(kind))),
                ("countAttempt", count),
                ("why", why),
            ])
        }
        "bounce" => {
            let failures: HashMap<String, JsString> = list(get("failures"))
                .iter()
                .map(|pair| (text(&list(pair)[0]), js(&list(pair)[1])))
                .collect();
            Value::String(scope_bounce_text(
                state(get("state")),
                &reasons(get("reasons")),
                &text(get("revision")),
                &failures,
            ))
        }
        "strip" => Value::String(without_scope_block(&js(get("prompt")))),
        "proofs" => {
            let verdict = some(input, "verdict", judgement);
            let (all, faulted) = (rows(get("rows")), rows(get("checkFaultRows")));
            let out = scope_delivery_proofs(&ScopeDeliveryInput {
                verdict: verdict.as_ref(),
                revision: &text(get("revision")),
                rows: &all,
                check_fault_rows: &faulted,
            });
            obj(vec![
                (
                    "proofs",
                    Some(arr(out.proofs.into_iter().map(Value::String))),
                ),
                ("rowsFailing", b(out.rows_failing)),
                ("checksFaulted", b(out.checks_faulted)),
                ("unmeasured", b(out.unmeasured)),
            ])
        }
        "read" => read(input),
        "measured" => measured_at_ms(get("value")).map_or(Value::Null, number),
        "receipt" => {
            suite_disagrees_with_receipt(get("payload").as_object(), &evidence(get("run")))
                .map_or(Value::Null, Value::String)
        }
        other => panic!("unknown op {other}"),
    }
}

fn run(case: &Case) -> Outcome {
    Outcome::Ok(sorted(&dispatch(case)))
}

fn check(path: &Path) {
    let cases = sb_replay::load(path).unwrap();
    let report = sb_replay::replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC3")
        .join(name)
}

#[test]
fn the_recorded_cases_match() {
    check(&fixture("cases-settle.json"));
}

#[test]
fn the_held_out_cases_match() {
    let held = fixture("heldout-settle.json");
    if sb_replay::exists(&held) {
        check(&held);
    }
    if let Some(more) = std::env::var_os("SB_HELD_OUT_SETTLE") {
        check(Path::new(&more));
    }
}
