//! The original's recorded decisions and command runs, against the port.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::World;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, load_here, replay};
use xtask::batch_policy::{Failed, Log, Outcome as Batch};
use xtask::dist_build::{Gate, State};
use xtask::fix_guarded::{Change, Plan};
use xtask::test_integrity::{self as integrity, FileChange, PINS, PinValue};
use xtask::{audit_gate, batch_policy, dist_build, fix_guarded, publish_lock, shrinkwrap};

fn text(v: &Value) -> String {
    v.as_str()
        .map_or_else(String::new, sb_js::JsString::to_string_lossy)
}

fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    static ABSENT: Value = Value::Undefined;
    v.get(key).unwrap_or(&ABSENT)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or_default()
}

fn string(s: &str) -> Value {
    Value::String(s.into())
}

fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| string(s)).collect())
}

fn number(n: usize) -> Value {
    Value::Number(n as f64)
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    let mut o = Object::new();
    for (k, v) in fields {
        o.insert(k, v);
    }
    Value::Object(o)
}

fn optional(s: Option<String>) -> Value {
    s.map_or(Value::Null, |s| string(&s))
}

fn optional_text(v: &Value) -> Option<String> {
    v.as_str().map(sb_js::JsString::to_string_lossy)
}

fn pin_value(v: Option<&PinValue>) -> Value {
    match v {
        None => Value::Null,
        Some(PinValue::Number(n)) => Value::Number(*n),
        Some(PinValue::Record(r)) => object(
            r.iter()
                .map(|(k, v)| (k.as_str(), Value::Number(*v)))
                .collect(),
        ),
    }
}

fn failed(v: &Value) -> Failed {
    Failed {
        file: text(get(v, "file")),
        test: v.get("test").map(text),
        message: text(get(v, "message")),
    }
}

fn failed_value(f: &Failed) -> Value {
    let mut fields = vec![("file", string(&f.file))];
    if let Some(test) = &f.test {
        fields.push(("test", string(test)));
    }
    fields.push(("message", string(&f.message)));
    object(fields)
}

#[derive(Default)]
struct Lines(Vec<Value>);

impl Log for Lines {
    fn log(&mut self, line: &str) {
        self.0.push(Value::Array(vec![string("log"), string(line)]));
    }
    fn error(&mut self, line: &str) {
        self.0
            .push(Value::Array(vec![string("error"), string(line)]));
    }
}

fn file_changes(v: &Value) -> Vec<FileChange> {
    list(v)
        .iter()
        .map(|f| FileChange {
            path: text(get(f, "path")),
            before: optional_text(get(f, "before")),
            after: optional_text(get(f, "after")),
            removed_assertions: get(f, "removedAssertions").as_number().unwrap_or(0.0) as usize,
        })
        .collect()
}

fn plan_value(plan: Plan) -> Value {
    match plan {
        Plan::NotJudged { why } => {
            object(vec![("judged", Value::Bool(false)), ("why", string(&why))])
        }
        Plan::Finding(finding) => object(vec![
            ("judged", Value::Bool(true)),
            ("finding", string(&finding)),
        ]),
        Plan::Run {
            tests,
            sources,
            skipped,
        } => object(vec![
            ("judged", Value::Bool(true)),
            ("tests", strings(&tests)),
            (
                "sources",
                Value::Array(
                    sources
                        .iter()
                        .map(|s| {
                            object(vec![
                                ("path", string(&s.path)),
                                ("oldPath", string(&s.old_path)),
                                ("added", Value::Bool(s.added)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "skipped",
                Value::Array(
                    skipped
                        .iter()
                        .map(|(path, why)| {
                            object(vec![("path", string(path)), ("why", string(why))])
                        })
                        .collect(),
                ),
            ),
        ]),
    }
}

fn dist_gate(input: &Value) -> Value {
    let world = World::new();
    for entry in list(get(input, "tree")) {
        let [rel, content, mtime] = list(entry) else {
            panic!("a tree entry has three parts");
        };
        world.write_at(
            &text(rel),
            &text(content),
            mtime.as_number().unwrap() as u64,
        );
    }
    let detectors: Vec<String> = list(get(input, "detectors")).iter().map(text).collect();
    let detectors: Vec<&str> = detectors.iter().map(String::as_str).collect();
    let changed: Vec<String> = list(get(input, "changed")).iter().map(text).collect();
    let related = get(input, "related").clone();
    let gate =
        dist_build::dist_build_gate(
            &world.root,
            &detectors,
            &changed,
            &mut |_, _, _| match &related {
                Value::Array(files) => Ok(files.iter().map(text).collect()),
                error => Err(text(error)),
            },
        )
        .unwrap();
    let (why, skip) = match gate {
        Gate::Skip(why) => (why, true),
        Gate::Run(why) => (why, false),
    };
    let freshness = dist_build::dist_freshness(&world.root).unwrap();
    let state = match freshness.state {
        State::Missing => "missing",
        State::Stale => "stale",
        State::Fresh => "fresh",
    };
    object(vec![
        ("why", string(&why)),
        ("skip", Value::Bool(skip)),
        (
            "freshness",
            object(vec![
                ("state", string(state)),
                ("why", string(&freshness.why)),
            ]),
        ),
    ])
}

/// Plays a recorded world's steps; `crashed` says where the original's error text is not kept.
fn play(steps: &Value, expected: &[Value]) -> Value {
    let world = World::new();
    // The tool takes its hooks from the repository, as the original took its scripts.
    for hook in ["pre-commit", "pre-push"] {
        world.executable(
            &format!("rust/xtask/git-hooks/{hook}"),
            &common::repository()
                .join("rust/xtask/git-hooks")
                .join(hook)
                .pipe_read(),
        );
    }
    let mut tracked: Vec<String> = Vec::new();
    let mut seen = Vec::new();
    for step in list(steps) {
        let parts = list(step);
        let op = text(&parts[0]);
        let part = |i: usize| parts.get(i).map(text).unwrap_or_default();
        match op.as_str() {
            "file" => {
                world.write(&part(1), &part(2));
                if !part(1).starts_with("bin/") {
                    tracked.push(part(1));
                }
            }
            "bytes" => {
                let bytes: Vec<u8> = list(&parts[2])
                    .iter()
                    .map(|b| b.as_number().unwrap() as u8)
                    .collect();
                world.write(&part(1), "");
                std::fs::write(world.path(&part(1)), bytes).unwrap();
                tracked.push(part(1));
            }
            "link" => {
                #[cfg(unix)]
                std::os::unix::fs::symlink(part(2), world.path(&part(1))).unwrap();
                #[cfg(windows)]
                std::os::windows::fs::symlink_file(part(2), world.path(&part(1))).unwrap();
                tracked.push(part(1));
            }
            "dir" => std::fs::create_dir_all(world.path(&part(1))).unwrap(),
            "exec" => world.executable(&part(1), &part(2)),
            "mtime" => world.touch(&part(1), parts[2].as_number().unwrap() as u64),
            "remove" => {
                std::fs::remove_file(world.path(&part(1))).unwrap();
                tracked.push(part(1));
            }
            "git" => {
                let args: Vec<String> = parts[1..].iter().map(text).collect();
                world.git(&args.iter().map(String::as_str).collect::<Vec<_>>());
            }
            "link-modules" => world.link_modules(),
            "commit" => {
                world.init();
                for file in tracked.drain(..) {
                    world.git(&["add", "-A", "--", &file]);
                }
                world.git(&["commit", "-q", "--allow-empty", "-m", &part(1)]);
            }
            _ => {
                let args: Vec<String> = list(&parts[1]).iter().map(text).collect();
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let extra: Vec<(String, String)> = parts
                    .get(2)
                    .and_then(Value::as_object)
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| (k.to_string_lossy(), text(v)))
                            .collect()
                    })
                    .unwrap_or_default();
                let extra: Vec<(&str, &str)> = extra
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let dir = part(3);
                // The gate runner starts other programs on its own streams, and itself. A test
                // batch whose child died of its own error says so on those streams too.
                let traced = matches!(
                    expected.get(seen.len()).map(|e| get(e, "stderr")),
                    Some(Value::Object(_))
                ) && args[0] == "test-batches";
                let said = if args[0] == "gates" || traced {
                    world.binary_with(&args, &extra)
                } else {
                    world.run_in(&dir, &args, &extra)
                };
                let kept = expected.get(seen.len()).map(|e| get(e, "stderr"));
                let stderr = world.mask(&said.stderr);
                seen.push(object(vec![
                    ("status", Value::Number(f64::from(said.status))),
                    ("stdout", string(&world.mask(&said.stdout))),
                    (
                        "stderr",
                        match kept {
                            Some(Value::Null) => Value::Null,
                            Some(Value::Object(_)) => {
                                object(vec![("threw", string(&thrown(&stderr)))])
                            }
                            _ => string(&stderr),
                        },
                    ),
                    ("calls", string(&world.mask(&world.calls()))),
                ]));
            }
        }
    }
    Value::Array(seen)
}

/// The messages of the errors that ended a command and the programs it started.
fn thrown(stderr: &str) -> String {
    // Node's own trace, from a program the command started: of it the recorder keeps the message.
    let stderr = stderr.replace("\r\n", "\n");
    if let Some((before, _)) = stderr.split_once("\n    at ") {
        let lines: Vec<&str> = before.split('\n').collect();
        let at = lines.iter().rposition(|line| {
            line.split_once(": ")
                .is_some_and(|(class, _)| class.split(' ').next().is_some_and(is_error_class))
        });
        if let Some(at) = at {
            let message = lines[at..].join("\n");
            return message.split_once(": ").unwrap().1.to_owned();
        }
    }
    let messages = stderr.strip_suffix('\n').unwrap_or(&stderr);
    assert!(messages.starts_with("Error: "), "{messages}");
    messages.replace("Error: ", "")
}

fn is_error_class(word: &str) -> bool {
    word.ends_with("Error") && word.chars().all(|c| c.is_ascii_alphabetic())
}

trait PipeRead {
    fn pipe_read(&self) -> String;
}

impl PipeRead for PathBuf {
    fn pipe_read(&self) -> String {
        std::fs::read_to_string(self).unwrap()
    }
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    let value = match case.op.as_str() {
        "judge_audit" => {
            let verdict = audit_gate::judge_audit(
                get(input, "report"),
                list(get(input, "exceptions")),
                &text(get(input, "project")),
                &text(get(input, "today")),
                "high",
            );
            match verdict {
                Ok(v) => object(vec![
                    ("ok", Value::Bool(v.ok)),
                    ("blocking", strings(&v.blocking)),
                    ("exempted", strings(&v.exempted)),
                    ("stale", strings(&v.stale)),
                ]),
                Err(e) => return type_error(e.to_string()),
            }
        }
        "validate_exceptions" => strings(&audit_gate::validate_exceptions(input)),
        "publish_lock" => {
            let shrinkwrap = Some(get(input, "shrinkwrap"));
            match publish_lock::check_publish_lock(get(input, "packageJson"), shrinkwrap) {
                Ok(None) => object(vec![("ok", Value::Bool(true))]),
                Ok(Some(message)) => object(vec![
                    ("ok", Value::Bool(false)),
                    ("message", string(&message)),
                ]),
                Err(e) => return type_error(e.to_string()),
            }
        }
        "shrinkwrap" => {
            let installed = get(input, "installed");
            match shrinkwrap::compare_install_to_shrinkwrap(get(input, "shrinkwrap"), |l| {
                installed.get(l).map(text)
            }) {
                Ok(c) => object(vec![
                    ("checked", number(c.checked)),
                    ("problems", strings(&c.problems)),
                ]),
                Err(e) => return type_error(e.to_string()),
            }
        }
        "format_failures" => {
            let failures: Vec<Failed> = list(input).iter().map(failed).collect();
            strings(&batch_policy::format_failures(&failures))
        }
        "run_all_batches" => {
            let batches: Vec<Vec<String>> = list(get(input, "batches"))
                .iter()
                .map(|b| list(b).iter().map(text).collect())
                .collect();
            let mut outcomes = list(get(input, "outcomes")).iter();
            let mut lines = Lines::default();
            let exit = batch_policy::run_all_batches(
                &batches,
                |_| match outcomes.next().unwrap() {
                    Value::String(s) => Err(s.to_string_lossy()),
                    Value::Number(n) => Ok(Batch::from(*n as i32)),
                    o => Ok(Batch {
                        exit_code: get(o, "exitCode").as_number().unwrap() as i32,
                        failures: list(get(o, "failures")).iter().map(failed).collect(),
                    }),
                },
                &mut lines,
            );
            object(vec![
                ("exit", Value::Number(f64::from(exit))),
                ("lines", Value::Array(lines.0)),
            ])
        }
        "failures_from_report" => Value::Array(
            batch_policy::failures_from_json_report(input, |f| f.replacen("/r/", "", 1))
                .iter()
                .map(failed_value)
                .collect(),
        ),
        "measure" => {
            let m = integrity::measure_test_text(&text(input));
            object(vec![
                ("cases", number(m.cases)),
                ("assertions", number(m.assertions)),
                ("skips", number(m.skips)),
                ("commented", number(m.commented)),
            ])
        }
        "removed_lines" => number(integrity::removed_assertion_lines(&text(input))),
        "find_weakening" => strings(&integrity::find_weakening(
            &file_changes(get(input, "files")),
            get(input, "sourceChanged").as_bool().unwrap(),
        )),
        "pins" => {
            let pin = &PINS[get(input, "pin").as_number().unwrap() as usize];
            let read =
                |key: &str| integrity::read_pin(optional_text(get(input, key)).as_deref(), pin);
            let (before, after) = (read("before"), read("after"));
            object(vec![
                ("before", pin_value(before.as_ref())),
                ("after", pin_value(after.as_ref())),
                (
                    "loosened",
                    strings(&integrity::pin_loosening(
                        pin,
                        before.as_ref(),
                        after.as_ref(),
                    )),
                ),
            ])
        }
        "trailer_block" => string(&integrity::trailer_block(&text(input))),
        "judge_commit" => {
            let verdict = integrity::judge_commit(&integrity::CommitInput {
                message: text(get(input, "message")),
                files: Vec::new(),
                source_changed: true,
                pins: Vec::new(),
                changed_paths: list(get(input, "changedPaths")).iter().map(text).collect(),
            });
            object(vec![
                ("findings", strings(&verdict.findings)),
                ("justification", optional(verdict.justification)),
                ("governed", strings(&verdict.governed)),
                ("governanceReason", optional(verdict.governance_reason)),
            ])
        }
        "classify_path" => Value::Array(vec![
            string(fix_guarded::classify_path(&text(input)).name()),
            Value::Bool(fix_guarded::is_runnable_test(&text(input))),
        ]),
        "fix_subject" => Value::Bool(fix_guarded::is_fix_subject(&text(input))),
        "plan_fix_commit" => {
            let changes: Vec<Change> = list(get(input, "changes"))
                .iter()
                .map(|c| Change {
                    status: text(get(c, "status")),
                    path: text(get(c, "path")),
                    old_path: text(get(c, "oldPath")),
                    code_changed: get(c, "codeChanged").as_bool(),
                })
                .collect();
            plan_value(fix_guarded::plan_fix_commit(
                &text(get(input, "subject")),
                &text(get(input, "message")),
                &changes,
            ))
        }
        "emitted_code" => {
            let env = std::env::vars_os().collect();
            let source = optional_text(get(input, "source"));
            match fix_guarded::emitted_code(
                &common::repository(),
                &env,
                source.as_deref(),
                &text(get(input, "file")),
            ) {
                Ok(out) => string(&out),
                Err(e) => return type_error(e.to_string()),
            }
        }
        "child_env" => {
            let env = input
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_string_lossy().into(), text(v).into()))
                .collect();
            let kept = fix_guarded::child_env(&env);
            let mut out = Object::new();
            for (k, v) in input.as_object().unwrap().iter() {
                if kept.contains_key(std::ffi::OsStr::new(&k.to_string_lossy())) {
                    out.insert(k.clone(), v.clone());
                }
            }
            Value::Object(out)
        }
        "dist_gate" => dist_gate(input),
        "cli" => {
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: the original threw", case.name);
            };
            play(input, list(expected))
        }
        other => panic!("unknown op {other}"),
    };
    Outcome::Ok(value)
}

fn type_error(message: String) -> Outcome {
    Outcome::Err {
        name: "TypeError".to_owned(),
        message,
    }
}

#[test]
fn the_port_says_what_the_original_said() {
    let fixture = std::env::var_os("SB_GATE_FIXTURE").map_or_else(
        || common::repository().join("rust/fixtures/xtask/W11-GATE1/cases.json"),
        PathBuf::from,
    );
    assert_replay(&fixture, run);
}

#[test]
fn the_port_says_what_the_original_said_to_the_checks_own_inputs() {
    let fixture = common::repository().join("rust/fixtures/xtask/W11-GATE1/heldout.json");
    let mut cases = load_here(&fixture).unwrap();
    // Unix only: a file of this case is named with `"`, which Windows refuses.
    cases.retain(|c| !(cfg!(windows) && c.name == "integrity-odd-names"));
    assert_all(&cases, run);
}

/// Names every case that differs, so that one run of a system not at hand shows them all.
fn assert_all(cases: &[Case], mut run: impl FnMut(&Case) -> Outcome) {
    let failed: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let report = replay(std::slice::from_ref(case), &mut run);
            (report.failed != 0).then(|| report.to_string())
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
