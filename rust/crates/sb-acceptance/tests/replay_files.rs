//! acceptance-files and acceptance-constructs against the cases recorded from the original: the
//! readers and renderers, and what each call leaves in a project's tree. `cases-files.json` and
//! `heldout-files.json` under `fixtures/sb-acceptance/W6-ACC3/`, recorded by `record-files.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use base64::Engine as _;
use sb_acceptance::campaign::acceptance_constructs::constructs_named_by;
use sb_acceptance::campaign::acceptance_files::*;
use sb_acceptance::campaign::scope_types::*;
use sb_js::json::{Object, Value};
use sb_js::{JsString, cmp16};
use sb_replay::{Case, Outcome, object};

fn at<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
}

fn js(v: &Value, key: &str) -> Option<JsString> {
    at(v, key).and_then(Value::as_str).cloned()
}

fn text(v: &Value, key: &str) -> String {
    js(v, key).unwrap_or_default().to_string_lossy()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    at(v, key).and_then(Value::as_array).unwrap_or(&[])
}

fn strings(v: &[Value]) -> Vec<String> {
    v.iter()
        .map(|s| s.as_str().unwrap().to_string_lossy())
        .collect()
}

fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}

fn arr(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn words(items: &[String]) -> Value {
    arr(items.iter().map(|i| s(i.as_str())))
}

fn check_of(v: &Value) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        rid: text(v, "rid"),
        setup: js(v, "setup"),
        act: js(v, "act"),
        observe: js(v, "observe"),
        body: js(v, "body"),
    }
}

fn row_of(v: &Value) -> RequirementRow {
    let number = |v: &Value, key| at(v, key).map(sb_replay::to_number);
    let flag = |v: &Value, key| at(v, key).and_then(Value::as_bool);
    let bounds = at(v, "bounds").map(|b| {
        if text(b, "kind") == "exact" {
            RequirementBounds::Exact {
                value: number(b, "value").unwrap(),
                tolerance: number(b, "tolerance").unwrap(),
                unit: None,
            }
        } else {
            RequirementBounds::Range {
                lo: number(b, "lo"),
                hi: number(b, "hi"),
                lo_exclusive: flag(b, "loExclusive"),
                hi_exclusive: flag(b, "hiExclusive"),
                unit: None,
                hi_first: false,
            }
        }
    });
    let span = at(v, "span").unwrap();
    RequirementRow {
        rid: text(v, "rid"),
        encoded: js(v, "text").unwrap(),
        label: None,
        text: js(v, "text").unwrap(),
        section: "s".into(),
        section_path: None,
        section_number: None,
        line: 1.0,
        span: RowSpan {
            start: number(span, "start").unwrap(),
            end: number(span, "end").unwrap(),
        },
        kind: REQUIREMENT_KINDS
            .into_iter()
            .find(|k| k.as_str() == text(v, "kind"))
            .unwrap(),
        source: RequirementSource::Extracted,
        bounds,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: "f".repeat(64),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

fn source_of(v: &Value) -> AcceptanceSource {
    let writer = at(v, "writer").unwrap();
    AcceptanceSource {
        milestone_id: text(v, "milestoneId"),
        path: text(v, "path"),
        sha256: text(v, "sha256"),
        source: js(v, "source").unwrap(),
        writer: AcceptanceWriter {
            provider: text(writer, "provider"),
            model: text(writer, "model"),
            independence: WriterIndependence::DifferentModel,
        },
        revisions: 1.0,
        tests: Vec::new(),
    }
}

fn harness_of(v: Option<&Value>) -> AcceptanceHarness {
    let part = |key| {
        v.and_then(|v| js(v, key))
            .map(|t| match t.to_string_lossy() {
                t if t == "<fixture>" => acceptance_fixture_source().to_owned(),
                t => t,
            })
    };
    AcceptanceHarness {
        asmdef: part("asmdef"),
        fixture: part("fixture"),
    }
}

fn rendered(out: &RenderedAcceptanceFile) -> Value {
    let tests = out.tests.iter().map(|t| {
        object([
            ("rid", s(t.rid.as_str())),
            ("testName", s(t.test_name.as_str())),
            ("bodySha", s(t.body_sha.as_str())),
            ("constructs", words(t.constructs.as_deref().unwrap())),
        ])
    });
    object([
        ("milestoneId", s(out.milestone_id.as_str())),
        ("path", s(out.path.as_str())),
        ("source", s(out.source.clone())),
        ("sha256", s(out.sha256.as_str())),
        ("tests", arr(tests)),
    ])
}

fn named(name: &JsString, path: &str, why: Option<&str>) -> Value {
    let mut out = Object::new();
    out.insert("name", s(name.clone()));
    out.insert("path", s(path));
    if let Some(why) = why {
        out.insert("why", s(why));
    }
    Value::Object(out)
}

fn plan(plan: &AcceptanceAssemblyPlan) -> Value {
    let mut out = Object::new();
    out.insert("asmdef", s(plan.asmdef.as_str()));
    out.insert("references", arr(plan.references.iter().cloned().map(s)));
    out.insert(
        "runtime",
        arr(plan.runtime.iter().map(|a| named(&a.name, &a.path, None))),
    );
    out.insert(
        "excluded",
        arr(plan
            .excluded
            .iter()
            .map(|a| named(&a.name, &a.path, Some(a.why)))),
    );
    if let Some(refusal) = &plan.refusal {
        out.insert(
            "refusal",
            object([
                ("kind", s(refusal.kind.as_str())),
                ("detail", s(refusal.detail.clone())),
            ]),
        );
    }
    Value::Object(out)
}

fn injection(i: &InputInjection) -> Value {
    let mut out = Object::new();
    out.insert("route", s(i.route.as_str()));
    out.insert("inputSystemPackage", Value::Bool(i.input_system_package));
    out.insert("ugui", Value::Bool(i.ugui));
    if let Some(handler) = i.active_input_handler {
        out.insert("activeInputHandler", s(handler.as_str()));
    }
    out.insert("detail", s(i.detail));
    Value::Object(out)
}

fn synced(r: &AcceptanceSyncResult) -> Value {
    object([
        ("tamper", words(&r.tamper)),
        ("written", words(&r.written)),
        ("deleted", words(&r.deleted)),
    ])
}

// ---- trees -----------------------------------------------------------------------------------------

struct Tree {
    base: String,
    /// The modes a new file and a new folder get here.
    fresh: (u32, u32),
    // Removed on drop.
    _dir: sb_replay::TempDir,
}

fn mode_of(path: &str) -> u32 {
    sb_log::node_fs::mode_of(&fs::symlink_metadata(path).unwrap()) & 0o7777
}

fn chmod(path: &str, mode: u32) {
    let _ = sb_log::node_fs::set_mode(path, mode);
}

impl Tree {
    fn new() -> Self {
        let dir = sb_replay::TempDir::new().unwrap();
        let base = sb_log::node_fs::canonicalize(dir.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let (file, folder) = (format!("{base}/probe-file"), format!("{base}/probe-dir"));
        fs::write(&file, "").unwrap();
        fs::create_dir(&folder).unwrap();
        let fresh = (mode_of(&file), mode_of(&folder));
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&folder).unwrap();
        Tree {
            base,
            fresh,
            _dir: dir,
        }
    }

    fn mask(&self, text: &str) -> String {
        text.replace(&self.base, "<base>")
    }

    fn unmask(&self, text: &str) -> String {
        text.replace("<base>", &self.base)
    }

    fn content(&self, bytes: &[u8]) -> Value {
        match std::str::from_utf8(bytes) {
            Ok(t) if t == acceptance_fixture_source() => s("<fixture>"),
            Ok(t) => s(self.mask(t)),
            Err(_) => object([(
                "b64",
                s(base64::engine::general_purpose::STANDARD.encode(bytes)),
            )]),
        }
    }

    fn walk(&self, rel: &str, out: &mut Vec<Value>) {
        let dir = if rel.is_empty() {
            self.base.clone()
        } else {
            format!("{}/{rel}", self.base)
        };
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by(|a, b| cmp16(a, b));
        for name in names {
            let child = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let path = format!("{}/{child}", self.base);
            let stat = fs::symlink_metadata(&path).unwrap();
            let mode = |fresh: u32| {
                let mode = sb_log::node_fs::mode_of(&stat) & 0o7777;
                if mode == fresh {
                    s("new")
                } else {
                    s(format!("{mode:o}"))
                }
            };
            if stat.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                let mut target = self.mask(&target.to_string_lossy());
                // Windows stores a link's target with its own separator.
                if cfg!(windows) {
                    target = target.replace('\\', "/");
                }
                out.push(arr([s(child), s("l"), s(target)]));
            } else if stat.is_dir() {
                out.push(arr([s(child.as_str()), s("d"), mode(self.fresh.1)]));
                self.walk(&child, out);
            } else {
                let content = self.content(&fs::read(&path).unwrap());
                out.push(arr([s(child), s("f"), mode(self.fresh.0), content]));
            }
        }
    }

    fn snapshot(&self) -> Value {
        let mut out = Vec::new();
        self.walk("", &mut out);
        Value::Array(out)
    }

    fn dirs(&self, dir: &str) {
        if dir == self.base || fs::symlink_metadata(dir).is_ok() {
            return;
        }
        if let Some((parent, _)) = dir.rsplit_once('/') {
            self.dirs(parent);
        }
        if fs::create_dir(dir).is_ok() {
            chmod(dir, 0o750);
        }
    }

    fn parent_dirs(&self, path: &str) {
        if let Some((parent, _)) = path.rsplit_once('/') {
            self.dirs(parent);
        }
    }

    fn step(&self, step: &Value) -> Option<Value> {
        let op = text(step, "op");
        let path = format!("{}/{}", self.base, text(step, "path"));
        match op.as_str() {
            "mkdir" => self.dirs(&path),
            "put" => {
                self.parent_dirs(&path);
                let content = match text(step, "text") {
                    t if t == "<fixture>" => acceptance_fixture_source().to_owned(),
                    t => self.unmask(&t),
                };
                let had = fs::symlink_metadata(&path).is_ok();
                let mode = at(step, "mode").map(|m| sb_replay::to_number(m) as u32);
                if fs::write(&path, content).is_ok() && (!had || mode.is_some()) {
                    chmod(&path, mode.unwrap_or(0o640));
                }
            }
            "rm" => {
                let _ = match fs::symlink_metadata(&path) {
                    Ok(stat) if stat.is_dir() => fs::remove_dir_all(&path),
                    _ => sb_log::node_fs::remove_file(&path),
                };
            }
            "link" => {
                self.parent_dirs(&path);
                let _ = sb_log::node_fs::symlink(&self.unmask(&text(step, "target")), &path);
            }
            _ => return Some(self.call(&op, step)),
        }
        None
    }

    fn call(&self, op: &str, step: &Value) -> Value {
        let root = format!("{}/{}", self.base, text(step, "root"));
        let changes = matches!(op, "materialize" | "restore" | "remove");
        let before = changes.then(|| self.snapshot());
        let sources: Vec<AcceptanceSource> = list(step, "sources").iter().map(source_of).collect();
        let harness = harness_of(at(step, "harness"));
        let mode = if text(step, "mode") == "committed" {
            AcceptanceMaterializeMode::Committed
        } else {
            AcceptanceMaterializeMode::Ephemeral
        };
        let value: Result<Value, AcceptanceFilesError> = match op {
            "materialize" => materialize(&root, &sources, mode, &harness).map(|r| synced(&r)),
            "restore" => restore_acceptance(&root, &sources, mode, &harness).map(|r| synced(&r)),
            "remove" => remove_ephemeral(&root).map(|r| {
                object([
                    ("removed", words(&r.removed)),
                    ("excludeCleared", Value::Bool(r.exclude_cleared)),
                ])
            }),
            "plan" => plan_acceptance_assembly(&root).map(|p| plan(&p)),
            "detect" => detect_input_injection(&root).map(|i| injection(&i)),
            "scan" => scan_foreign_acceptance_namespace(&root).map(|hits| words(&hits)),
            "digest" => {
                let cap = at(step, "cap")
                    .and_then(Value::as_number)
                    .map(|c| c as usize);
                public_surface_digest(&root, &strings(list(step, "tokens")), cap).map(s)
            }
            "fileSet" => acceptance_file_set(&root, &sources, &harness).map(|files| {
                arr(files.into_iter().map(|(path, content)| {
                    let content = if content == *acceptance_fixture_source() {
                        s("<fixture>")
                    } else {
                        s(content)
                    };
                    arr([s(path), content])
                }))
            }),
            _ => panic!("unknown step {op}"),
        };
        let mut out = Object::new();
        match value {
            Ok(value) => out.insert("ok", value),
            Err(error) => {
                let mut said = self.mask(&error.to_string());
                // The recorded paths are `path.join`'s on Unix; on Windows it joins with `\`.
                if cfg!(windows) {
                    said = said.replace('\\', "/");
                }
                out.insert("err", s(said))
            }
        };
        if let Some(before) = before {
            out.insert("before", before);
            out.insert("after", self.snapshot());
        }
        Value::Object(out)
    }
}

fn run(case: &Case) -> Outcome {
    let input = case.input.as_array().unwrap();
    let null = Value::Null;
    let first = input.first().unwrap_or(&null);
    let word = || first.as_str().unwrap().clone();
    let failed = |e: AcceptanceFilesError| match e {
        AcceptanceFilesError::Js(e) => Outcome::from(e),
        e => Outcome::error("Error", e.to_string()),
    };
    match case.op.as_str() {
        "unrooted" => {
            let opts = &input[1];
            let allowed = strings(list(opts, "allowed"));
            let calls = strings(list(opts, "calls"));
            let allowed: Vec<&str> = allowed.iter().map(String::as_str).collect();
            let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
            let opts = UnrootedNamesOptions {
                allowed: &allowed,
                var_allowed: at(opts, "varAllowed").and_then(Value::as_bool) == Some(true),
                calls: &calls,
            };
            unrooted_names(&word(), &opts)
                .map_or_else(Outcome::from, |names| Outcome::ok(words(&names)))
        }
        "lint" => {
            lint_acceptance_body(&row_of(first), &check_of(&input[1])).map_or_else(failed, |r| {
                Outcome::ok(object([
                    ("ok", Value::Bool(r.ok)),
                    ("problems", words(&r.problems)),
                ]))
            })
        }
        "facts" => {
            let check = check_of(&input[1]);
            Outcome::ok(object([
                ("asserts", Value::Bool(system_asserts_row(&row_of(first)))),
                ("sha", s(check_body_sha(&check))),
                ("constructs", words(&constructs_named_by(&check).unwrap())),
            ]))
        }
        "render" => {
            let tests: Vec<(RequirementRow, AcceptanceCheckBody)> = input[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    (
                        row_of(at(t, "row").unwrap()),
                        check_of(at(t, "check").unwrap()),
                    )
                })
                .collect();
            let tests: Vec<AcceptanceTestInput<'_>> = tests
                .iter()
                .map(|(row, check)| AcceptanceTestInput { row, check })
                .collect();
            render_acceptance_file(&word().to_string_lossy(), &tests)
                .map_or_else(failed, |out| Outcome::ok(rendered(&out)))
        }
        "ident" => {
            let id = word().to_string_lossy();
            Outcome::ok(words(&[
                acceptance_ident(&id),
                acceptance_file_path(&id),
                acceptance_guid(&id),
            ]))
        }
        "fault" => Outcome::ok(harness_fault_of(&word()).map_or(Value::Null, |c| s(c.as_str()))),
        "asmdef" => {
            let refs: Vec<JsString> = first
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().clone())
                .collect();
            Outcome::ok(s(render_acceptance_asmdef(&refs)))
        }
        "doc" => {
            let injection = at(first, "route").map(|_| InputInjection {
                route: [
                    InputRoute::InputSystem,
                    InputRoute::EventSystem,
                    InputRoute::None,
                ]
                .into_iter()
                .find(|r| r.as_str() == text(first, "route"))
                .unwrap(),
                input_system_package: true,
                ugui: false,
                active_input_handler: None,
                detail: Box::leak(text(first, "detail").into_boxed_str()),
            });
            Outcome::ok(s(harness_api_doc(injection.as_ref())))
        }
        "constants" => Outcome::ok(arr([
            s(ACCEPTANCE_ASSEMBLY_NAME),
            s(ACCEPTANCE_ASMDEF_PATH),
            s(ACCEPTANCE_FIXTURE_PATH),
            Value::Number(f64::from(ACCEPTANCE_TEST_TIMEOUT_MS)),
            Value::Number(MAX_ACCEPTANCE_BODY_LINES as f64),
            arr(HARNESS_FAULT_CODES.map(|c| s(c.as_str()))),
            arr(ACCEPTANCE_HARNESS_MEMBERS.map(s)),
            s(acceptance_fixture_source()),
        ])),
        "tree" | "norepo" | "surface" => {
            let tree = Tree::new();
            let steps = first.as_array().unwrap();
            Outcome::ok(arr(steps.iter().filter_map(|step| tree.step(step))))
        }
        other => panic!("unknown op {other}"),
    }
}

/// A tree case with a file or folder name that Windows refuses to make.
fn has_name_windows_cannot_make(case: &Case) -> bool {
    matches!(case.op.as_str(), "tree" | "norepo" | "surface")
        && case
            .input
            .as_array()
            .and_then(<[Value]>::first)
            .and_then(Value::as_array)
            .is_some_and(|steps| {
                steps.iter().any(|step| {
                    ["path", "root"].iter().any(|key| {
                        text(step, key).split('/').any(|name| {
                            name.contains(['<', '>', ':', '"', '|', '?', '*', '\\'])
                                || (name.ends_with(['.', ' ']) && name != "." && name != "..")
                        })
                    })
                })
            })
}

/// Windows keeps no permission bits: what Node reads of a new file or folder is what it reads of
/// every one, so the modes of a recorded snapshot all read as a new one's there.
fn without_modes(value: &Value) -> Value {
    match value {
        Value::Array(items) => match items.as_slice() {
            [path, Value::String(kind), _, rest @ ..]
                if (*kind == "d" && rest.is_empty()) || (*kind == "f" && rest.len() == 1) =>
            {
                let mut entry = vec![path.clone(), Value::String(kind.clone()), s("new")];
                entry.extend(rest.iter().cloned());
                Value::Array(entry)
            }
            items => arr(items.iter().map(without_modes)),
        },
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (k.clone(), without_modes(v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

fn replay(file: &str, keep: impl Fn(&Case) -> bool) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC3")
        .join(file);
    let mut cases = sb_replay::load(&path).unwrap();
    cases.retain(keep);
    assert!(!cases.is_empty());
    if cfg!(windows) {
        cases.retain(|case| !has_name_windows_cannot_make(case));
        for case in &mut cases {
            if let Outcome::Ok(value) = &mut case.expect {
                *value = without_modes(value);
            }
        }
    }
    let report = sb_replay::replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}

#[test]
fn the_readers_and_renderers_match_the_original() {
    replay("cases-files.json", |c| {
        !matches!(c.op.as_str(), "tree" | "norepo" | "surface")
    });
}

#[test]
fn every_tree_change_matches_the_original() {
    replay("cases-files.json", |c| {
        matches!(c.op.as_str(), "tree" | "surface")
    });
}

/// The walk up for a repository goes to `/`: this holds only where the temp folder is in none.
#[test]
fn a_project_in_no_repository_matches_the_original() {
    replay("cases-files.json", |c| c.op == "norepo");
}

/// Inputs the port never saw while it was written (another seed).
#[test]
fn held_out_inputs_match_the_original() {
    replay("heldout-files.json", |c| c.op != "norepo");
}
