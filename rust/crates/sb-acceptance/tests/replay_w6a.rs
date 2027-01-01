//! Cases recorded from the original (`fixtures/sb-acceptance/W6-ACC4/record-a.ts`):
//! `cases-a.json`, and `heldout-a.json` of another seed, recorded after the port matched.
//! `check-a.json` is the checker's (`check-a.ts`); `SB_HELD_OUT_A` names one more. The evidence database is also written by each side and read by
//! the other (`driver-a.ts`; needs `node` on `PATH`).

#![allow(clippy::unwrap_used)]

mod slashed;

use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use sb_acceptance::campaign::evidence_ledger::*;
use sb_acceptance::campaign::negative_controls::*;
use sb_acceptance::campaign::playthrough_worst_perf::with_worst_perf;
use sb_acceptance::campaign::producer_evidence::*;
use sb_acceptance::campaign::project_identity::*;
use sb_acceptance::campaign::types::{PlaythroughEvidence, PlaythroughPerf, PlaythroughSession};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::{Case, Outcome, TempDir, to_number};
use sb_sqlite::Db;
use sb_verify::agents::autonomy::built_as_specified::{
    BuiltAsSpecifiedIo, DefaultBuiltAsSpecifiedIo,
};
use sb_verify::unity::project_fs::{Matcher, SceneWiringIo};

static NULL: Value = Value::Null;

fn s(v: &str) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn n(v: f64) -> Value {
    Value::Number(v)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn maybe(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(JsString::to_string_lossy)
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn optional<const N: usize>(pairs: [(&str, Option<Value>); N]) -> Value {
    let present = pairs.into_iter().filter_map(|(k, v)| Some((k, v?)));
    Value::Object(present.collect::<Object>())
}
fn strings(v: &[String]) -> Value {
    Value::Array(v.iter().map(|x| s(x)).collect())
}

// ---- identity --------------------------------------------------------------------------------------
fn identity_value(i: &ProjectIdentity) -> Value {
    optional([
        ("read", Some(Value::Bool(i.read))),
        ("bundleIds", Some(Value::Object(i.bundle_ids.clone()))),
        ("why", i.why.as_deref().map(s)),
        ("companyName", i.company_name.as_deref().map(s)),
        ("productName", i.product_name.as_deref().map(s)),
        ("orientation", i.orientation.map(|o| s(o.as_str()))),
    ])
}

fn orientation(v: &str) -> ScreenOrientation {
    match v {
        "portrait" => ScreenOrientation::Portrait,
        "landscape" => ScreenOrientation::Landscape,
        _ => ScreenOrientation::Auto,
    }
}

fn read_case(input: &Value) -> Outcome {
    let given = input.get("text").map(text);
    let fail = maybe(input.get("fail"));
    let read = read_project_identity("/p", &|_| match &fail {
        Some(message) => Err(message.clone()),
        None => Ok(given.clone().unwrap()),
    });
    Outcome::ok(identity_value(&read.unwrap()))
}

fn judge_case(args: &[Value]) -> Outcome {
    let i = &args[0];
    let identity = ProjectIdentity {
        read: field(i, "read").as_bool().unwrap(),
        why: maybe(i.get("why")),
        company_name: maybe(i.get("companyName")),
        product_name: maybe(i.get("productName")),
        bundle_ids: field(i, "bundleIds").as_object().unwrap().clone(),
        orientation: maybe(i.get("orientation")).map(|o| orientation(&o)),
    };
    let gdd = maybe(Some(&args[1]));
    let handheld = args[2].as_bool().unwrap();
    let asks = spec_orientation(gdd.as_deref()).unwrap();
    let v = identity_answers_spec(&identity, gdd.as_deref(), handheld).unwrap();
    let assumptions = v
        .assumptions
        .iter()
        .map(|a| {
            sb_replay::object([
                ("kind", s(&a.kind)),
                ("what", s(&a.what)),
                ("value", s(&a.value)),
                ("why", s(&a.why)),
            ])
        })
        .collect();
    let verdict = optional([
        ("measured", Some(Value::Bool(v.measured))),
        ("assumptions", Some(Value::Array(assumptions))),
        ("lines", Some(strings(&v.lines))),
        ("refusal", v.refusal.as_deref().map(s)),
    ]);
    Outcome::ok(sb_replay::object([
        ("asks", asks.map_or(Value::Null, |a| s(a.as_str()))),
        ("verdict", verdict),
    ]))
}

// ---- worst performance -----------------------------------------------------------------------------
fn number(v: Option<&Value>) -> Option<f64> {
    v.map(to_number)
}

fn playthrough(v: &Value) -> PlaythroughEvidence {
    PlaythroughEvidence {
        found: field(v, "found").as_bool().unwrap(),
        scene: v.get("scene").and_then(Value::as_str).cloned(),
        perf: v.get("perf").map(|p| PlaythroughPerf {
            medium: field(p, "medium").as_str().unwrap().clone(),
            boot_seconds: number(p.get("bootSeconds")),
            play_seconds: to_number(field(p, "playSeconds")),
            play_frames: to_number(field(p, "playFrames")),
            avg_fps: number(p.get("avgFps")),
            worst_frame_ms: number(p.get("worstFrameMs")),
        }),
        sessions: v.get("sessions").map(|all| {
            list(all)
                .iter()
                .map(|x| PlaythroughSession {
                    index: number(x.get("index")),
                    outcome: x.get("outcome").and_then(Value::as_str).cloned(),
                    seconds: number(x.get("seconds")),
                    ..PlaythroughSession::default()
                })
                .collect()
        }),
        ..PlaythroughEvidence::default()
    }
}

fn playthrough_value(e: &PlaythroughEvidence) -> Value {
    let perf = e.perf.as_ref().map(|p| {
        optional([
            ("medium", Some(js(&p.medium))),
            ("bootSeconds", p.boot_seconds.map(n)),
            ("playSeconds", Some(n(p.play_seconds))),
            ("playFrames", Some(n(p.play_frames))),
            ("avgFps", p.avg_fps.map(n)),
            ("worstFrameMs", p.worst_frame_ms.map(n)),
        ])
    });
    let sessions = e.sessions.as_ref().map(|all| {
        Value::Array(
            all.iter()
                .map(|x| {
                    optional([
                        ("index", x.index.map(n)),
                        ("outcome", x.outcome.as_ref().map(js)),
                        ("seconds", x.seconds.map(n)),
                    ])
                })
                .collect(),
        )
    });
    optional([
        ("found", Some(Value::Bool(e.found))),
        ("scene", e.scene.as_ref().map(js)),
        ("perf", perf),
        ("sessions", sessions),
    ])
}

// ---- worlds ----------------------------------------------------------------------------------------
fn build(world: &Value) -> TempDir {
    let root = TempDir::new().unwrap();
    for file in list(field(world, "files")) {
        let pair = list(file);
        let at = root.join(&text(&pair[0]));
        let body = pair[1].as_str().unwrap().to_string_lossy();
        // A name already taken by a folder is left, as the recorder left it.
        if fs::create_dir_all(Path::new(&at).parent().unwrap()).is_ok() {
            let _ = fs::write(&at, body);
        }
    }
    for link in list(field(world, "links")) {
        let pair = list(link);
        let at = root.join(&text(&pair[0]));
        if fs::create_dir_all(Path::new(&at).parent().unwrap()).is_ok() {
            let target = root.join(&text(&pair[1]));
            let _ = sb_log::node_fs::symlink(&target, &at);
        }
    }
    root
}

fn masked(root: &TempDir, value: &Value) -> Value {
    let written = json::stringify(value).unwrap();
    // The root as the JSON writes it: a `\` of Windows is escaped there.
    let quoted = json::stringify(&Value::from(root.path().as_str())).unwrap();
    let inside = quoted.trim_matches('"');
    slashed::under(&json::parse(&written.replace(inside, "$T")).unwrap(), "$T")
}

fn artifact_case(args: &[Value]) -> Outcome {
    let root = build(&args[0]);
    // `path.join` of the recorder.
    let at = sb_js::path::join(&[&root.path(), &text(&args[1])]);
    let digest = artifact_digest(Some(&at));
    let ask = at.clone();
    let again = sb_rt::run(async move { artifact_digest_async(Some(&ask), None).await }).unwrap();
    let manifest = artifact_manifest(&at);
    let or_null = |v: Option<String>| v.map_or(Value::Null, Value::from);
    let out = sb_replay::object([
        ("digest", or_null(digest)),
        ("again", or_null(again)),
        (
            "manifest",
            manifest.map_or(Value::Null, |m| {
                Value::Array(m.files.iter().map(js).collect())
            }),
        ),
        ("layout", s(&player_layout_root(&at))),
    ]);
    Outcome::ok(masked(&root, &out))
}

/// The on-disk reader, telling what it was asked.
#[derive(Default)]
struct Logged {
    calls: RefCell<Vec<String>>,
}

impl SceneWiringIo for Logged {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.calls.borrow_mut().push(format!("list {dir}"));
        DefaultBuiltAsSpecifiedIo.list_files(dir, matches)
    }
    fn read_file(&self, path: &str) -> std::io::Result<String> {
        self.calls.borrow_mut().push(format!("read {path}"));
        DefaultBuiltAsSpecifiedIo.read_file(path)
    }
    fn exists(&self, path: &str) -> bool {
        self.calls.borrow_mut().push(format!("exists {path}"));
        DefaultBuiltAsSpecifiedIo.exists(path)
    }
}

impl BuiltAsSpecifiedIo for Logged {}

fn controls_case(args: &[Value]) -> Outcome {
    let root = build(&args[0]);
    let gdd = maybe(Some(&args[1]));
    let handheld = args[2].as_bool().unwrap();
    let io = Logged::default();
    let controls =
        run_negative_controls(&root.path(), gdd.as_deref(), handheld, Some(&io)).unwrap();
    let listed = controls
        .iter()
        .map(|c| {
            optional([
                ("gate", Some(s(&c.gate))),
                ("defect", Some(s(&c.defect))),
                ("fired", Some(Value::Bool(c.fired))),
                ("skipped", c.skipped.as_deref().map(s)),
                ("detail", Some(js(&c.detail))),
            ])
        })
        .collect();
    let lines = describe_negative_controls(&controls);
    let out = sb_replay::object([
        ("controls", Value::Array(listed)),
        ("lines", Value::Array(lines.iter().map(js).collect())),
        ("calls", strings(&io.calls.borrow())),
    ]);
    Outcome::ok(masked(&root, &out))
}

// ---- the ledger ------------------------------------------------------------------------------------
const NOW: f64 = 1_800_000_000_000.0;

fn ticket(v: &Value) -> EvidenceTicket {
    let b = field(v, "binding");
    let medium = |m: &Value| EvidenceMedium::parse(&text(m)).unwrap();
    EvidenceTicket {
        issued_at: to_number(field(v, "issuedAt")),
        requested_sessions: v.get("requestedSessions").map(|r| match r {
            Value::Array(all) => RequestedSessions::List(all.iter().map(to_number).collect()),
            _ => RequestedSessions::All,
        }),
        binding: EvidenceBinding {
            campaign_id: text(field(b, "campaignId")),
            generation: to_number(field(b, "generation")),
            milestone_id: text(field(b, "milestoneId")),
            attempt_id: text(field(b, "attemptId")),
            run_id: text(field(b, "runId")),
            kind: EvidenceKind::parse(&text(field(b, "kind"))).unwrap(),
            medium: match field(b, "medium") {
                Value::Array(all) => AskedMedium::AnyOf(all.iter().map(medium).collect()),
                one => AskedMedium::One(medium(one)),
            },
            revision: text(field(b, "revision")),
            dirty: field(b, "dirty").as_bool().unwrap(),
            target: maybe(b.get("target")),
            process_owned: None,
            owns_process: None,
            artifact_sha256: maybe(b.get("artifactSha256")),
        },
    }
}

fn decision(v: &Value) -> EvidenceDecision {
    if field(v, "admitted").as_bool().unwrap() {
        // Only the decision is stored: the record is any.
        let record = parse_producer_evidence(Some(&JsString::from(
            r#"{"schemaVersion":1,"runId":"r","kind":"compile","medium":"editor","execution":{"completed":true,"exitCode":0,"timedOut":false}}"#,
        )))
        .unwrap();
        return EvidenceDecision::Admitted {
            record_sha256: String::new(),
            record: Box::new(record),
        };
    }
    EvidenceDecision::Refused {
        refusal: EvidenceRefusal::parse(&text(field(v, "refusal"))).unwrap(),
        detail: field(v, "detail").as_str().unwrap().clone(),
    }
}

fn receipt(v: &Value) -> Option<JsString> {
    match v {
        Value::Null => None,
        Value::String(x) => Some(x.clone()),
        other => {
            let unit = field(other, "ch").as_str().unwrap().units().to_vec();
            let times = to_number(field(other, "repeat")) as usize;
            Some(JsString::from_units(unit.repeat(times)))
        }
    }
}

fn row_value(row: &LedgerRow, before: f64) -> Value {
    let received = row.received_at.map(|at| {
        // The recorder pinned the clock; the port's is the machine's.
        assert!(at >= before && at <= sb_rt::date_now(), "received_at {at}");
        n(NOW)
    });
    let row_object = optional([
        ("runId", Some(s(&row.run_id))),
        ("campaignId", Some(s(&row.campaign_id))),
        ("generation", Some(n(row.generation))),
        ("milestoneId", Some(s(&row.milestone_id))),
        ("attemptId", Some(s(&row.attempt_id))),
        ("kind", Some(s(&row.kind))),
        ("medium", Some(s(&row.medium))),
        ("target", row.target.as_deref().map(s)),
        ("issuedAt", Some(n(row.issued_at))),
        ("state", Some(s(&row.state))),
        ("receivedAt", received),
        ("refusal", row.refusal.as_deref().map(s)),
        ("detail", row.detail.as_deref().map(s)),
        ("recordSha256", row.record_sha256.as_deref().map(s)),
    ]);
    sb_replay::object([("row", row_object), ("says", js(&describe_ledger_row(row)))])
}

fn ledger_case(args: &[Value], db: &Db) -> Outcome {
    let dir = TempDir::new().unwrap();
    let ledger = EvidenceLedger::new(db, &dir.join("sub/evidence.db")).unwrap();
    let before = sb_rt::date_now();
    let out = list(&args[0])
        .iter()
        .map(|op| {
            if let Some(t) = op.get("issue") {
                ledger.issue(&ticket(t)).unwrap();
                Value::Null
            } else if let Some(x) = op.get("settle") {
                let bytes = receipt(field(x, "bytes"));
                let done = ledger
                    .settle(
                        &text(field(x, "runId")),
                        bytes.as_ref(),
                        &decision(field(x, "decision")),
                    )
                    .unwrap();
                s(done.as_str())
            } else {
                let x = field(op, "list");
                let rows = ledger
                    .for_milestone(
                        &text(field(x, "campaignId")),
                        &text(field(x, "milestoneId")),
                    )
                    .unwrap();
                Value::Array(rows.iter().map(|r| row_value(r, before)).collect())
            }
        })
        .collect();
    ledger.close().unwrap();
    Outcome::ok(Value::Array(out))
}

fn run(case: &Case, db: &Db) -> Outcome {
    if case.op == "read" {
        return read_case(&list(&case.input)[0]);
    }
    let args = list(&case.input);
    match case.op.as_str() {
        "judge" => judge_case(args),
        "perf" => {
            let rounds: Vec<PlaythroughEvidence> = list(&args[1]).iter().map(playthrough).collect();
            Outcome::ok(playthrough_value(&with_worst_perf(
                &playthrough(&args[0]),
                &rounds,
            )))
        }
        "artifact" => artifact_case(args),
        "controls" => controls_case(args),
        "ledger" => ledger_case(args, db),
        other => Outcome::error("unknown", other),
    }
}

/// A `controls` case whose names sort differently without their case: NTFS lists them so, and the
/// controls read the scenes in the order listed.
fn listed_otherwise(case: &Case) -> bool {
    if case.op != "controls" {
        return false;
    }
    let world = &list(&case.input)[0];
    let names: Vec<String> = list(field(world, "files"))
        .iter()
        .map(|f| text(&list(f)[0]))
        .collect();
    let (mut bytes, mut folded) = (names.clone(), names);
    bytes.sort_by_key(|p| p.split('/').map(str::to_owned).collect::<Vec<_>>());
    folded.sort_by_key(|p| p.split('/').map(str::to_uppercase).collect::<Vec<_>>());
    bytes != folded
}

/// The outcome without its `calls`.
fn without_calls(value: &Value) -> Value {
    let Value::Object(object) = value else {
        return value.clone();
    };
    let kept = object
        .iter()
        .filter(|(key, _)| key.to_string_lossy() != "calls")
        .map(|(key, item)| (key.clone(), item.clone()));
    Value::Object(kept.collect::<Object>())
}

fn check(path: &Path) {
    let mut cases = sb_replay::load_here(path).unwrap();
    assert!(!cases.is_empty());
    let db = Db::spawn().unwrap();
    // On Windows the order of the reads of such a case, and so where they end, is the file
    // system's: what the controls found is compared as recorded, what they read is not.
    let loose: std::collections::HashSet<String> = cases
        .iter()
        .filter(|case| cfg!(windows) && listed_otherwise(case))
        .map(|case| case.name.clone())
        .collect();
    for case in &mut cases {
        if let Outcome::Ok(value) = &mut case.expect
            && loose.contains(&case.name)
        {
            *value = without_calls(value);
        }
    }
    let report = sb_replay::replay(&cases, |case| match run(case, &db) {
        Outcome::Ok(value) if loose.contains(&case.name) => Outcome::Ok(without_calls(&value)),
        other => other,
    });
    assert_eq!(report.failed, 0, "{report}");
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC4")
        .join(name)
}

#[test]
fn recorded_evidence_identity_and_control_cases() {
    check(&fixture("cases-a.json"));
}

#[test]
fn held_out_evidence_identity_and_control_cases() {
    check(&fixture("heldout-a.json"));
}

#[test]
fn checker_evidence_identity_and_control_cases() {
    check(&fixture("check-a.json"));
}

#[test]
fn named_held_out_evidence_identity_and_control_cases() {
    if let Ok(path) = std::env::var("SB_HELD_OUT_A") {
        check(Path::new(&path));
    }
}

// ---- one file, two processes -----------------------------------------------------------------------

/// Sends one request to the original and gives its answer.
fn node(dir: &TempDir, what: &str, db: &str) -> Value {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let sandbox =
        sb_log::node_fs::canonicalize(repository.join("rust/crates/sb-replay/node/sandbox.mjs"))
            .unwrap();
    let home = dir.join("node-home");
    fs::create_dir_all(&home).unwrap();
    let mut child = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(fixture("driver-a.ts"))
        .current_dir(&repository)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        // Node does not start without SystemRoot on Windows.
        .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("TMPDIR", &home)
        .env("STRADA_HOME", dir.join("home"))
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node is needed to run the original beside the port");
    let request = sb_replay::object([("do", s(what)), ("db", s(db))]);
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json::stringify(&request).unwrap()
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    json::parse(String::from_utf8(output.stdout).unwrap().trim()).unwrap()
}

/// What the driver's `write` does, done by the port.
fn port_writes(ledger: &EvidenceLedger) {
    let issue = |run: &str, at: f64, change: &dyn Fn(&mut EvidenceBinding)| {
        let mut binding = EvidenceBinding {
            campaign_id: "c1".to_owned(),
            generation: 1.0,
            milestone_id: "m1".to_owned(),
            attempt_id: "a ü😀".to_owned(),
            run_id: run.to_owned(),
            kind: EvidenceKind::PlayerBuild,
            medium: AskedMedium::AnyOf(vec![EvidenceMedium::Player, EvidenceMedium::Device]),
            revision: "a".repeat(40),
            dirty: false,
            target: None,
            process_owned: None,
            owns_process: None,
            artifact_sha256: None,
        };
        change(&mut binding);
        ledger
            .issue(&EvidenceTicket {
                binding,
                issued_at: at,
                requested_sessions: None,
            })
            .unwrap();
    };
    issue("run-a", 3.0, &|b| b.target = Some("Android".to_owned()));
    issue("run-b", 1.5, &|b| {
        b.medium = AskedMedium::One(EvidenceMedium::Editor);
        b.kind = EvidenceKind::Compile;
    });
    let big = [
        ("run-d", "y".repeat(262_144)),
        ("run-e", "y".repeat(262_145)),
        ("run-f", "😀".repeat(131_072)),
    ];
    for (run, _) in &big {
        issue(run, 4.0, &|_| {});
    }
    issue("run-c", 2.0, &|b| {
        b.generation = 2.5;
        b.attempt_id = String::new();
    });
    let admitted = decision(&sb_replay::object([("admitted", Value::Bool(true))]));
    let bytes = JsString::from("{\"a\":\"😀\"}");
    ledger.settle("run-a", Some(&bytes), &admitted).unwrap();
    let refused = EvidenceDecision::Refused {
        refusal: EvidenceRefusal::parse("EVIDENCE_MISSING").unwrap(),
        detail: JsString::from(format!("{}😀tail", "d".repeat(499)).as_str()),
    };
    ledger.settle("run-b", None, &refused).unwrap();
    for (run, bytes) in big {
        let bytes = JsString::from(bytes.as_str());
        ledger.settle(run, Some(&bytes), &admitted).unwrap();
    }
}

fn port_rows(ledger: &EvidenceLedger) -> Value {
    let rows = ledger.for_milestone("c1", "m1").unwrap();
    Value::Array(
        rows.iter()
            .map(|r| {
                sb_replay::object([
                    ("says", js(&describe_ledger_row(r))),
                    ("state", s(&r.state)),
                ])
            })
            .collect(),
    )
}

#[test]
fn each_side_reads_and_writes_on_the_ledger_the_other_wrote() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let (by_node, by_port) = (dir.join("node/e.db"), dir.join("port/e.db"));

    let node_wrote = node(&dir, "write", &by_node);
    let ledger = EvidenceLedger::new(&db, &by_port).unwrap();
    port_writes(&ledger);
    ledger.close().unwrap();
    let node_read = node(&dir, "read", &by_port);
    // The same calls leave the same file, and each reads the other's as its own.
    assert_eq!(
        json::stringify(field(&node_read, "holds")).unwrap(),
        json::stringify(field(&node_wrote, "holds")).unwrap()
    );
    assert_eq!(field(&node_read, "rows"), field(&node_wrote, "rows"));

    let ledger = EvidenceLedger::new(&db, &by_node).unwrap();
    assert_eq!(&port_rows(&ledger), field(&node_wrote, "rows"));
    // And writes on: the pending run of the other's file is settled here.
    let admitted = decision(&sb_replay::object([("admitted", Value::Bool(true))]));
    let done = ledger
        .settle("run-c", Some(&JsString::from("x")), &admitted)
        .unwrap();
    assert_eq!(done.as_str(), "recorded");
    let after = port_rows(&ledger);
    ledger.close().unwrap();
    assert_eq!(&after, field(&node(&dir, "read", &by_node), "rows"));
}
