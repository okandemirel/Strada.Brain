//! Cases recorded from the original (`fixtures/sb-acceptance/W6-ACC1/record-c.ts`):
//! `cases-c.json`, and `heldout-c.json` of another seed, recorded after the port matched.
//! `SB_HELD_OUT_C` names one more.

#![allow(clippy::unwrap_used)]

mod check;
mod slashed;

use std::path::Path;

use sb_acceptance::campaign::artifact_run_command::artifact_run_command;
use sb_acceptance::campaign::file_freshness::{FILE_MTIME_TOLERANCE_MS, written_before};
use sb_acceptance::campaign::how_to_run::*;
use sb_acceptance::campaign::producer_evidence::*;
use sb_acceptance::campaign::producer_failure::{ProducerFailure, receipt_of_failure};
use sb_acceptance::campaign::project_repository::{certainly_no_repository, git_above};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir, number, object, to_number};

static NULL: Value = Value::Null;

// ---- values ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn maybe(v: &Value) -> Option<String> {
    v.as_str().map(JsString::to_string_lossy)
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn given<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| !matches!(v, Value::Null))
}
fn truth(v: &Value) -> Option<bool> {
    v.as_bool()
}
fn numbers(v: &Value) -> Vec<f64> {
    list(v).iter().map(to_number).collect()
}
fn optional<const N: usize>(pairs: [(&str, Option<Value>); N]) -> Value {
    let present = pairs.into_iter().filter_map(|(k, v)| Some((k, v?)));
    Value::Object(present.collect::<Object>())
}

// ---- evidence --------------------------------------------------------------------------------------
fn medium(v: &Value) -> EvidenceMedium {
    EvidenceMedium::parse(&text(v)).unwrap()
}
fn ticket(v: &Value) -> EvidenceTicket {
    let b = field(v, "binding");
    let asked = field(b, "medium");
    EvidenceTicket {
        issued_at: to_number(field(v, "issuedAt")),
        requested_sessions: given(v, "requestedSessions").map(|r| match r {
            Value::Array(_) => RequestedSessions::List(numbers(r)),
            _ => RequestedSessions::All,
        }),
        binding: EvidenceBinding {
            campaign_id: text(field(b, "campaignId")),
            generation: to_number(field(b, "generation")),
            milestone_id: text(field(b, "milestoneId")),
            attempt_id: text(field(b, "attemptId")),
            run_id: text(field(b, "runId")),
            kind: EvidenceKind::parse(&text(field(b, "kind"))).unwrap(),
            medium: match asked {
                Value::Array(media) => AskedMedium::AnyOf(media.iter().map(medium).collect()),
                one => AskedMedium::One(medium(one)),
            },
            revision: text(field(b, "revision")),
            dirty: truth(field(b, "dirty")).unwrap(),
            target: maybe(field(b, "target")),
            process_owned: truth(field(b, "processOwned")),
            owns_process: given(b, "ownsProcess").map(|m| list(m).iter().map(medium).collect()),
            artifact_sha256: maybe(field(b, "artifactSha256")),
        },
    }
}

fn session(x: &SessionObservation) -> Value {
    optional([
        ("identitySource", x.identity_source.map(|v| s(v.as_str()))),
        ("requestedIndex", Some(number(x.requested_index))),
        ("index", Some(number(x.index))),
        ("observedIndex", x.observed_index.map(number)),
        ("identityVerified", Some(x.identity_verified.into())),
        ("actions", Some(number(x.actions))),
        ("outcome", Some(js(&x.outcome))),
        ("reachedOutcome", Some(x.reached_outcome.into())),
        ("seconds", Some(number(x.seconds))),
    ])
}

fn evidence(r: &ProducerEvidence) -> Value {
    let execution = object([
        ("completed", r.execution.completed.into()),
        (
            "exitCode",
            r.execution.exit_code.map_or(Value::Null, number),
        ),
        ("timedOut", r.execution.timed_out.into()),
    ]);
    optional([
        ("schemaVersion", Some(number(1.0))),
        ("runId", Some(js(&r.run_id))),
        ("kind", Some(s(r.kind.as_str()))),
        ("medium", Some(s(r.medium.as_str()))),
        ("revision", r.revision.as_ref().map(js)),
        ("target", r.target.as_ref().map(js)),
        ("artifactSha256", r.artifact_sha256.as_ref().map(js)),
        ("execution", Some(execution)),
        (
            "sessions",
            r.sessions
                .as_ref()
                .map(|all| Value::Array(all.iter().map(session).collect())),
        ),
        ("sessionCount", r.session_count.map(number)),
        ("payload", r.payload.clone().map(Value::Object)),
    ])
}

fn decision(d: &EvidenceDecision) -> Value {
    match d {
        EvidenceDecision::Admitted {
            record_sha256,
            record,
        } => object([
            ("admitted", true.into()),
            ("recordSha256", s(record_sha256)),
            ("record", evidence(record)),
        ]),
        EvidenceDecision::Refused { refusal, detail } => object([
            ("admitted", false.into()),
            ("refusal", s(refusal.as_str())),
            ("detail", js(detail)),
        ]),
    }
}

fn receive(input: &[Value]) -> Value {
    let [t, bytes, transport, opts] = input else {
        panic!("four arguments");
    };
    let t = (!matches!(t, Value::Null)).then(|| ticket(t));
    let transport = ExecutionObservation {
        completed: truth(field(transport, "completed")).unwrap(),
        exit_code: given(transport, "exitCode").map(to_number),
        timed_out: truth(field(transport, "timedOut")).unwrap(),
    };
    let opts = ReceiveOptions {
        revision_now: maybe(field(opts, "revisionNow")),
        dirty_now: truth(field(opts, "dirtyNow")),
        artifact_sha256: maybe(field(opts, "artifactSha256")),
        source_unknown: truth(field(opts, "sourceUnknown")),
    };
    let bytes = bytes.as_str();
    decision(&receive_evidence(t.as_ref(), bytes, &transport, &opts))
}

// ---- how to run ------------------------------------------------------------------------------------
fn facts(v: &Value) -> HowToRunFacts {
    let m = |key: &str| maybe(field(v, key));
    let scenes = |key: &str| list(field(v, key)).iter().map(text).collect();
    HowToRunFacts {
        project_root: text(field(v, "projectRoot")),
        unity_version: m("unityVersion"),
        unity_version_note: m("unityVersionNote"),
        entry_scene: m("entryScene"),
        entry_objects: given(v, "entryObjects").map(to_number),
        entry_note: m("entryNote"),
        scaffolding: scenes("scaffolding"),
        unclassified: scenes("unclassified"),
        other_enabled: to_number(field(v, "otherEnabled")),
        core_loop: m("coreLoop"),
        core_loop_note: m("coreLoopNote"),
        gdd_path: m("gddPath"),
        suite_verdict: m("suiteVerdict"),
        suite_unfiltered: truth(field(v, "suiteUnfiltered")),
        suite_note: m("suiteNote"),
        test_platform: m("testPlatform"),
    }
}

fn version(v: UnityVersion) -> Value {
    optional([
        ("version", v.version.as_deref().map(s)),
        ("note", v.note.as_deref().map(s)),
    ])
}

// ---- worlds ----------------------------------------------------------------------------------------
fn world(steps: &Value) -> TempDir {
    let root = TempDir::new().unwrap();
    for step in list(steps) {
        let parts = list(step);
        let kind = text(parts.first().unwrap());
        let at = root.join(&text(parts.get(1).unwrap()));
        let body = parts.get(2).map(text).unwrap_or_default();
        std::fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
        match kind.as_str() {
            "dir" => std::fs::create_dir_all(&at).unwrap(),
            "link" => sb_log::node_fs::symlink(&body, &at).unwrap(),
            _ => std::fs::write(&at, body).unwrap(),
        }
    }
    root
}

fn run(case: &Case) -> Outcome {
    let input = list(&case.input);
    let arg = |i: usize| input.get(i).unwrap_or(&NULL);
    Outcome::Ok(match case.op.as_str() {
        "parse" => match parse_producer_evidence(arg(0).as_str()) {
            Ok(record) => evidence(&record),
            Err(refusal) => s(refusal.as_str()),
        },
        "receive" => receive(input),
        "asked" => match sessions_requested(maybe(arg(0)).as_deref()) {
            RequestedSessions::All => s("all"),
            RequestedSessions::List(all) => Value::Array(all.into_iter().map(number).collect()),
        },
        "batch" => next_session_batch(to_number(arg(0)), &numbers(arg(1)), to_number(arg(2)))
            .map_or(Value::Undefined, Value::from),
        "fit" => {
            let budget = (!matches!(arg(2), Value::Null)).then(|| to_number(arg(2)));
            number(sessions_that_fit_one_run(
                to_number(arg(0)),
                to_number(arg(1)),
                budget,
            ))
        }
        "sha" => Value::Array(vec![
            record_sha256(&text(arg(0))).into(),
            is_sha256(&text(arg(0))).into(),
        ]),
        "runId" => {
            let mut n = 0;
            let mut uuid = || {
                n += 1;
                format!("00000000-0000-4000-8000-{n:012}")
            };
            Value::from(vec![issue_run_id(&mut uuid), issue_run_id(&mut uuid)])
        }
        "receipt" => receipt_of_failure(arg(0).get("receipt")).map_or(Value::Undefined, |r| js(&r)),
        "failure" => {
            let failure = ProducerFailure::new(text(arg(0)), arg(1).as_str().cloned());
            let of = receipt_of_failure(failure.receipt_property().as_ref());
            Value::Array(vec![
                s(ProducerFailure::NAME),
                s(&failure.to_string()),
                failure.receipt.as_ref().map_or(Value::Null, js),
                of.as_ref().map_or(Value::Null, js),
            ])
        }
        "tolerance" => number(FILE_MTIME_TOLERANCE_MS),
        "fresh" => written_before(to_number(arg(0)), to_number(arg(1))).into(),
        "command" => {
            let out = artifact_run_command(maybe(arg(0)).as_deref());
            optional([
                ("command", out.command.as_deref().map(s)),
                ("note", out.note.as_deref().map(s)),
            ])
        }
        "loop" => match extract_core_loop(&text(arg(0))) {
            Ok(found) => found.map_or(Value::Null, |v| js(&v)),
            Err(e) => return e.into(),
        },
        "verdict" => match test_platform_from_verdict(maybe(arg(0)).as_deref()) {
            Ok(found) => found.map_or(Value::Null, s),
            Err(e) => return e.into(),
        },
        "suite" => s(&suite_command(&text(arg(0)), maybe(arg(1)).as_deref())),
        "render" => s(&render_how_to_run(&facts(arg(0)))),
        "version" => version(read_unity_version("/p", |_| match maybe(arg(1)) {
            Some(message) => Err(message),
            None => Ok(text(arg(0))),
        })),
        "disk" => {
            let root = world(arg(0));
            let found = version(read_unity_version(
                &root.join(&text(arg(1))),
                read_file_utf8,
            ));
            let masked = found.as_object().unwrap().iter().map(|(k, v)| {
                (
                    k.clone(),
                    s(&slashed::path(&text(v).replace(&root.path(), "$T"))),
                )
            });
            Value::Object(masked.collect::<Object>())
        }
        "git" => {
            let root = world(arg(0));
            git_above(&format!("{}/{}", root.path(), text(arg(1)))).into()
        }
        "norepo" => {
            let root = world(arg(0));
            let project = format!("{}/{}", root.path(), text(arg(1)));
            certainly_no_repository(&project, |name| maybe(field(arg(2), name))).into()
        }
        other => panic!("unknown operation {other}"),
    })
}

#[test]
fn the_check_cases_replay_equal() {
    check::replay("c-", run);
}

#[test]
fn the_port_answers_as_the_original_did() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-acceptance/W6-ACC1");
    let held_out = fixtures.join("heldout-c.json");
    let mut files = vec![fixtures.join("cases-c.json")];
    if sb_replay::exists(&held_out) {
        files.push(held_out);
    }
    for path in files {
        let mut cases = sb_replay::load_here(&path).unwrap();
        assert!(!cases.is_empty(), "{}: no cases", path.display());
        // A file where a folder of the path should be is `ENOENT` to Windows, `ENOTDIR` to
        // Linux.
        if cfg!(windows) {
            cases.retain(|case| case.name != "disk-parent-is-a-file");
        }
        let report = sb_replay::replay(&cases, run);
        assert_eq!(report.failed, 0, "{}: {report}", path.display());
    }
    if let Ok(more) = std::env::var("SB_HELD_OUT_C") {
        sb_replay::assert_replay(Path::new(&more), run);
    }
}
