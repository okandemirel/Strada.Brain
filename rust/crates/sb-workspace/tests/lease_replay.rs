//! Lease scenarios recorded from the original (`fixtures/sb-workspace/W4-WS2/record.ts`) on real
//! git repositories: `cases.json`, and `heldout.json` of another seed, recorded after the port
//! matched. `SB_HELD_OUT` names one more.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use common::TempDir;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_js::json::{self, Object, Value};
use sb_js::jsre::{self, RegExp};
use sb_replay::{Case, Outcome};
use sb_workspace::agents::multi::lease_seed_sidecar::{SeedMap, SeedStamp};
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_workspace::agents::multi::workspace_lease_manager::*;
use sb_workspace::core::bootstrap_stages::workspace_lease_setup::create_workspace_lease_manager;

type Calls = Rc<RefCell<Vec<Value>>>;

fn s(v: &str) -> Value {
    Value::from(v)
}
fn n(v: f64) -> Value {
    Value::Number(v)
}
fn b(v: bool) -> Value {
    Value::Bool(v)
}
fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}
fn strings(items: &[String]) -> Value {
    list(items.iter().map(|i| s(i)).collect())
}
fn obj(entries: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], |a| a)
}
fn number(v: &Value) -> f64 {
    sb_replay::to_number(v)
}

// ---- pure rules ------------------------------------------------------------------------------------
fn stamp(v: &Value) -> Option<SeedStamp> {
    if matches!(v, Value::Null) {
        return None;
    }
    let get = |key: &str| v.get(key).map_or(f64::NAN, number);
    Some(SeedStamp {
        m: get("m"),
        s: get("s"),
        c: get("c"),
        absent: v.get("absent").is_some(),
        h: v.get("h").map(text),
    })
}

fn stamp_value(st: &SeedStamp) -> Value {
    let mut out = Object::new();
    out.insert("m", n(st.m));
    out.insert("s", n(st.s));
    out.insert("c", n(st.c));
    if st.absent {
        out.insert("absent", true);
    }
    if let Some(h) = &st.h {
        out.insert("h", h.as_str());
    }
    Value::Object(out)
}

fn seed_map(v: &Value) -> SeedMap {
    items(v)
        .iter()
        .map(|e| (text(&items(e)[0]), stamp(&items(e)[1]).unwrap()))
        .collect()
}

// ---- results ---------------------------------------------------------------------------------------
fn commit_value(r: &WorkspaceCommitResult) -> Value {
    let mut out = Object::new();
    out.insert("written", strings(&r.written));
    out.insert("conflicts", strings(&r.conflicts));
    if let Some(v) = &r.refused_system_owned {
        out.insert("refusedSystemOwned", strings(v));
    }
    if let Some(v) = &r.refused_framework_package {
        out.insert("refusedFrameworkPackage", strings(v));
    }
    out.insert("removed", strings(&r.removed));
    out.insert("deleted", strings(&r.deleted));
    out.insert("failed", strings(&r.failed));
    out.insert(
        "conflictsQuarantinedUnder",
        r.conflicts_quarantined_under
            .as_deref()
            .map_or(Value::Null, s),
    );
    out.insert("quarantined", n(r.quarantined));
    if let Some(c) = &r.captures_pruned {
        out.insert(
            "capturesPruned",
            obj(vec![
                ("removed", n(c.removed)),
                ("bytes", n(c.bytes)),
                ("kept", n(c.kept)),
                ("unmarked", n(c.unmarked)),
            ]),
        );
    }
    if let Some(c) = &r.commits_replayed {
        let mut inner = Object::new();
        inner.insert("replayed", n(c.replayed));
        inner.insert("skipped", n(c.skipped));
        inner.insert("shas", strings(&c.shas));
        if let Some(subs) = &c.submodules {
            let subs = subs.iter().map(|sub| {
                let mut entry = Object::new();
                entry.insert("path", sub.path.as_str());
                entry.insert("replayed", n(sub.replayed));
                if let Some(note) = &sub.note {
                    entry.insert("note", note.as_str());
                }
                Value::Object(entry)
            });
            inner.insert("submodules", list(subs.collect()));
        }
        out.insert("commitsReplayed", inner);
    }
    if let Some(c) = &r.change_review {
        out.insert(
            "changeReview",
            obj(vec![
                ("id", s(&c.id)),
                ("path", s(&c.path)),
                ("changes", n(c.changes)),
                ("undoable", n(c.undoable)),
            ]),
        );
    }
    Value::Object(out)
}

// ---- worlds ----------------------------------------------------------------------------------------
struct World {
    root: String,
    leases: Vec<(String, Rc<dyn WorkspaceLease>)>,
    manager: Option<WorkspaceLeaseManager>,
    fail: Rc<RefCell<Option<String>>>,
    calls: Calls,
}

impl World {
    fn at(&self, text: &str) -> String {
        let mut out = text.replace("$T", &self.root);
        for (name, lease) in &self.leases {
            out = out.replace(&format!("$L{name}"), &lease.path());
        }
        out
    }

    fn at_value(&self, v: &Value) -> Value {
        let mut text = json::stringify(v)
            .unwrap()
            .replace("$T", &in_json(&self.root));
        for (name, lease) in &self.leases {
            text = text.replace(&format!("$L{name}"), &in_json(&lease.path()));
        }
        json::parse(&text).unwrap()
    }

    fn lease(&self, name: &str) -> Option<Rc<dyn WorkspaceLease>> {
        self.leases
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, l)| l.clone())
    }

    fn runner(&self) -> WorkspaceCommandRunner {
        let real = default_runner();
        let calls = self.calls.clone();
        let fail = self.fail.clone();
        Rc::new(
            move |params: WorkspaceCommandParams| -> WorkspaceCommandFuture {
                calls.borrow_mut().push(list(vec![
                    strings(&params.args),
                    s(&params.cwd),
                    n(params.timeout_ms),
                    params.max_output.map_or(Value::Null, n),
                ]));
                let stop = fail
                    .borrow()
                    .as_ref()
                    .is_some_and(|part| params.args.join(" ").contains(part.as_str()));
                if stop {
                    return Box::pin(async {
                        Err(sb_contracts::AppError::new("the runner was stopped here"))
                    });
                }
                real(params)
            },
        )
    }
}

fn git(cwd: &str, args: &[String]) -> Value {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .unwrap();
    list(vec![
        out.status.code().map_or(Value::Null, |c| n(c.into())),
        s(&String::from_utf8_lossy(&out.stdout)),
    ])
}

fn tree(root: &str, leases: &[(String, Rc<dyn WorkspaceLease>)]) -> Value {
    fn hidden(name: &str) -> bool {
        let suffixed = [".seed", ".claim", ".commit"]
            .iter()
            .any(|end| name.ends_with(end) || name.ends_with(&format!("{end}.json")));
        suffixed
            || [
                ".strada-lease",
                "lease-seed",
                "lease-owner",
                "ledger",
                "review.json",
                "manifest.json",
            ]
            .iter()
            .any(|part| {
                if part.ends_with(".json") {
                    name.ends_with(part)
                } else {
                    name.contains(part)
                }
            })
    }
    fn walk(dir: &Path, prefix: &str, ids: &[(String, String)], out: &mut Vec<Value>) {
        let key = |name: &str| {
            let mut text = name.to_owned();
            for (acquired, id) in ids {
                text = text.replace(id.as_str(), acquired);
                text = text.replace(id.get(..8).unwrap_or(id), acquired);
            }
            text
        };
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != ".git")
            .collect();
        names.sort_by_key(|name| key(name));
        for name in names {
            let full: PathBuf = dir.join(&name);
            let rel = format!("{prefix}{name}");
            let meta = std::fs::symlink_metadata(&full).unwrap();
            if meta.is_symlink() {
                let to = std::fs::read_link(&full).unwrap();
                out.push(list(vec![
                    s(&format!("{rel} ->")),
                    s(&to.to_string_lossy()),
                ]));
            } else if meta.is_dir() {
                out.push(list(vec![s(&format!("{rel}/")), Value::Null]));
                walk(&full, &format!("{rel}/"), ids, out);
            } else if hidden(&name) {
                out.push(list(vec![s(&rel), Value::Null]));
            } else {
                let body = std::fs::read(&full).unwrap();
                out.push(list(vec![s(&rel), s(&String::from_utf8_lossy(&body))]));
            }
        }
    }
    let ids: Vec<(String, String)> = leases
        .iter()
        .map(|(name, lease)| (name.clone(), lease.id()))
        .collect();
    let mut out = Vec::new();
    if Path::new(root).exists() {
        walk(Path::new(root), "", &ids, &mut out);
    }
    list(out)
}

fn opt_text(v: &Value, key: &str) -> Option<String> {
    v.get(key).map(text)
}

async fn step(world: &mut World, step: Value) -> Result<Value, String> {
    let has = |key: &str| step.get(key);
    if let Some(path) = has("write") {
        let path = world.at(&text(path));
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&path, world.at(&text(step.get("text").unwrap())))
            .map_err(|e| e.to_string())?;
    } else if let Some(path) = has("rm") {
        let path = world.at(&text(path));
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path).unwrap(),
            Ok(_) => std::fs::remove_file(&path).unwrap(),
            Err(_) => {}
        }
    } else if let Some(path) = has("link") {
        let path = world.at(&text(path));
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        sb_log::node_fs::symlink(&world.at(&text(step.get("to").unwrap())), &path)
            .map_err(|e| e.to_string())?;
    } else if let Some(path) = has("repo") {
        let path = world.at(&text(path));
        std::fs::create_dir_all(&path).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test Baker"],
            &["config", "user.email", "baker@example.invalid"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(
                &path,
                &args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
            );
        }
    } else if let Some(args) = has("git") {
        let args: Vec<String> = items(args).iter().map(|a| world.at(&text(a))).collect();
        return Ok(git(&args[0], &args[1..]));
    } else if let Some(options) = has("manager") {
        let options = world.at_value(options);
        let built = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: text(options.get("projectRoot").unwrap()),
            lease_root: opt_text(&options, "leaseRoot"),
            prefer_git_worktree: options
                .get("preferGitWorktree")
                .map(|v| matches!(v, Value::Bool(true))),
            additional_excludes: options
                .get("additionalExcludes")
                .map(|v| items(v).iter().map(text).collect()),
            command_runner: Some(world.runner()),
            ..Default::default()
        });
        world.manager = Some(built.map_err(|e| e.to_string())?);
    } else if let Some(setup) = has("setup") {
        let env = world.at_value(setup.get("env").unwrap());
        let env = move |name: &str| env.get(name).map(text);
        let project = world.at(&text(setup.get("project").unwrap()));
        let built = create_workspace_lease_manager(&project, Some(&env), None);
        world.manager = Some(built.map_err(|e| e.to_string())?);
    } else if let Some(name) = has("acquire") {
        let request = step
            .get("request")
            .map_or_else(|| obj(vec![]), |r| world.at_value(r));
        let request = WorkspaceLeaseRequest {
            label: opt_text(&request, "label"),
            worker_id: opt_text(&request, "workerId"),
            force_temp_copy: matches!(request.get("forceTempCopy"), Some(Value::Bool(true))),
            source_root: opt_text(&request, "sourceRoot"),
        };
        let manager = world.manager.as_ref().unwrap();
        let lease = manager
            .acquire_lease(request)
            .await
            .map_err(|e| e.to_string())?;
        world.leases.push((text(name), lease.clone()));
        let kind = match lease.kind() {
            WorkspaceLeaseKind::GitWorktree => "git-worktree",
            WorkspaceLeaseKind::TempCopy => "temp-copy",
        };
        return Ok(obj(vec![
            ("kind", s(kind)),
            ("path", s(&lease.path())),
            ("sourceRoot", s(&lease.source_root())),
            ("leaseRoot", s(&lease.lease_root())),
            ("label", lease.label().map_or(Value::Null, |v| s(&v))),
            ("workerId", lease.worker_id().map_or(Value::Null, |v| s(&v))),
        ]));
    } else if let Some(name) = has("commit") {
        let lease = world.lease(&text(name)).ok_or("no such lease")?;
        let result = lease.commit().await.map_err(|e| e.to_string())?;
        return Ok(commit_value(&result));
    } else if let Some(name) = has("release") {
        let lease = world.lease(&text(name)).ok_or("no such lease")?;
        lease.release().await.map_err(|e| e.to_string())?;
    } else if has("dispose").is_some() {
        world.manager.as_ref().unwrap().dispose().await;
    } else if let Some(part) = has("fail") {
        *world.fail.borrow_mut() = part.as_str().map(|v| v.to_string_lossy());
    } else if let Some(from) = has("move") {
        std::fs::rename(
            world.at(&text(from)),
            world.at(&text(step.get("to").unwrap())),
        )
        .map_err(|e| e.to_string())?;
    } else if let Some(path) = has("owner") {
        let path = world.at(&text(path));
        let body = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let mut owner = json::parse(&body).unwrap();
        if let Value::Object(map) = &mut owner {
            map.insert("pid", n(number(step.get("pid").unwrap())));
        }
        std::fs::write(&path, json::stringify(&owner).unwrap()).unwrap();
    } else if let Some(path) = has("tree") {
        return Ok(tree(&world.at(&text(path)), &world.leases));
    } else {
        let path = world.at(&text(step.get("history").unwrap()));
        let words = |w: &[&str]| w.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        return Ok(list(vec![
            git(&path, &words(&["log", "--format=%s|%an", "-n", "12"])),
            git(&path, &words(&["status", "--porcelain", "-uall"])),
        ]));
    }
    Ok(Value::Null)
}

fn log_after(mark: &str) -> Value {
    let all = sb_log::get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    list(
        all[from..]
            .iter()
            .map(|e| {
                list(vec![
                    s(e.level.name()),
                    Value::String(e.message.clone()),
                    e.meta.clone().map_or(Value::Null, Value::Object),
                ])
            })
            .collect(),
    )
}

/// `root` as it is written inside a JSON text.
fn in_json(root: &str) -> String {
    root.replace('\\', "\\\\")
}

/// A JSON text of answers with its root named `$T`. On Windows the original joins with `\\`
/// where the recording has `/`, and git answers with `/`.
fn without_root(text: &str, root: &str) -> String {
    if !cfg!(windows) {
        return text.replace(root, "$T");
    }
    let once = in_json(root);
    let text = text
        // Also inside a JSON text that an answer holds.
        .replace(&in_json(&once), "$T")
        .replace(&once, "$T")
        .replace(&root.replace('\\', "/"), "$T");
    slashed(&text)
}

/// The separators of a JSON text as `/`; what is recorded is read the same way, so that a `\\`
/// that is no separator compares equal too.
fn slashed(text: &str) -> String {
    text.replace(r"\\\\", "/").replace(r"\\", "/")
}

/// The same masks as the recording's, in the same order.
fn mask(value: &Value, root: &str) -> Value {
    let mut text = json::stringify(value).unwrap();
    let real = std::fs::canonicalize(root).unwrap();
    if cfg!(windows) {
        text = without_root(&text, root);
    } else {
        for spelled in [real.to_string_lossy().as_ref(), root] {
            text = text.replace(spelled, "$T");
        }
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut ids: Vec<Vec<u16>> = Vec::new();
    let mut uuid = RegExp::from_str(
        "[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}",
        "g",
    )
    .unwrap();
    wide = jsre::replace_fn(&wide, &mut uuid, &mut |m: &jsre::Match, input: &[u16]| {
        let id: Vec<u16> = m.as_slice(input).to_vec();
        let at = ids.iter().position(|seen| *seen == id).unwrap_or_else(|| {
            ids.push(id);
            ids.len() - 1
        });
        format!("$U{at}").encode_utf16().collect()
    });
    for (pattern, with) in [
        (
            r"(orphan-|lease-staging\/|staging\/|lease-changes\/|lease-conflicts\/)[0-9a-f]{8}(?![0-9a-z-])",
            "$1$$S",
        ),
        (r#""id":"[0-9a-f]{8}""#, r#""id":"$$S""#),
        (r"\.[0-9a-f]{8}\.(part|tmp)", ".$$S.$1"),
        (r"\b[0-9a-f]{40}\b", "$$H"),
        // A short id may be all digits, which the next pattern takes for a number.
        (r#""head":"[0-9a-f]{7,12}""#, r#""head":"$$h""#),
        (
            r"\b(?=[0-9a-f]*[a-f])(?=[0-9a-f]*[0-9])[0-9a-f]{7,12}\b",
            "$$h",
        ),
        (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "$$time"),
        (r#""stack":"(?:[^"\\]|\\.)*""#, r#""stack":"$$stack""#),
    ] {
        let mut re = RegExp::from_str(pattern, "g").unwrap();
        let with: Vec<u16> = with.encode_utf16().collect();
        wide = jsre::replace(&wide, &mut re, &with);
    }
    json::parse(&String::from_utf16_lossy(&wide)).unwrap()
}

fn scenario(steps: Vec<Value>) -> Value {
    let temp = TempDir::new().unwrap();
    let root = common::native(temp.join("w"));
    std::fs::create_dir_all(&root).unwrap();
    let at = root.clone();
    let results = common::run(async move {
        let mut world = World {
            root: at,
            leases: Vec::new(),
            manager: None,
            fail: Rc::default(),
            calls: Rc::default(),
        };
        let mut results = Vec::new();
        for (i, one) in steps.into_iter().enumerate() {
            world.calls.borrow_mut().clear();
            let mark = format!("step {i} of {}", world.root);
            sb_log::logger::get_logger_safe()
                .info(mark.as_str(), None)
                .unwrap();
            let result = match step(&mut world, one).await {
                Ok(value) => value,
                Err(message) => obj(vec![("err", s(&message))]),
            };
            let calls = std::mem::take(&mut *world.calls.borrow_mut());
            results.push(obj(vec![
                ("result", result),
                ("calls", list(calls)),
                ("log", log_after(&mark)),
            ]));
        }
        list(results)
    });
    mask(&results, &root)
}

fn run(case: &Case) -> Outcome {
    let input = items(&case.input).to_vec();
    match case.op.as_str() {
        "stamp" => {
            let st = stamp(&input[0]);
            let now = &input[1];
            Outcome::ok(list(vec![
                b(existed_at_seed(st.as_ref())),
                b(stamp_unchanged(
                    st.as_ref(),
                    number(now.get("mtimeMs").unwrap()),
                    number(now.get("size").unwrap()),
                    now.get("ctimeMs").map(number),
                )),
            ]))
        }
        "gone" => Outcome::ok(b(is_already_gone(
            input[0].as_str().map(|v| v.to_string_lossy()).as_deref(),
        ))),
        "reconcile" => {
            let before = seed_map(&input[0]);
            let mut source = seed_map(&input[1]);
            let moved = reconcile_seed_baseline(&before, &mut source);
            let map = source
                .iter()
                .map(|(rel, st)| list(vec![s(rel), stamp_value(st)]))
                .collect();
            Outcome::ok(list(vec![n(moved as f64), list(map)]))
        }
        "scenario" => Outcome::ok(scenario(items(&input[0]).to_vec())),
        op => panic!("unknown op {op}"),
    }
}

/// The file a call looks up in the last commit or hashes, where it does either.
fn looked_up(call: &Value) -> Option<String> {
    let args = items(call).first().map(items)?;
    let texts: Vec<String> = args
        .iter()
        .map(|a| a.as_str().map(|v| v.to_string_lossy()).unwrap_or_default())
        .map(|a| a.to_string())
        .collect();
    let has = |arg: &str| texts.iter().any(|t| t == arg);
    if has("rev-parse") && has("--verify") {
        return Some(texts.last()?.strip_prefix("$H:")?.to_owned());
    }
    let path = |t: &String| t.strip_prefix("--path=").map(str::to_owned);
    has("hash-object").then(|| texts.iter().find_map(path))?
}

/// The original looks several files up at once, and which goes first differs from one of its runs
/// to the next: lookups next to each other are put in the order of their files. The calls of one
/// file keep theirs.
fn in_file_order(outcome: Outcome) -> Outcome {
    let Outcome::Ok(Value::Array(steps)) = &outcome else {
        return outcome;
    };
    let ordered = steps.iter().map(|step| {
        let (Value::Object(step), Some(Value::Array(calls))) = (step, step.get("calls")) else {
            return step.clone();
        };
        let mut calls = calls.clone();
        for run in calls.chunk_by_mut(|a, b| looked_up(a).is_some() && looked_up(b).is_some()) {
            run.sort_by_cached_key(looked_up);
        }
        let mut step = step.clone();
        step.insert("calls", Value::Array(calls));
        Value::Object(step)
    });
    let ordered = Value::Array(ordered.collect());
    // On Windows the walk goes in the system's own order, the original's too; the recording has
    // Linux's.
    Outcome::Ok(match cfg!(windows) {
        true => lists_sorted(&ordered),
        false => ordered,
    })
}

/// `value` with the lists of files a commit names, and the lines of a file, put in one order.
fn lists_sorted(value: &Value) -> Value {
    const LISTS: [&str; 6] = [
        "written",
        "conflicts",
        "removed",
        "deleted",
        "failed",
        "sample",
    ];
    match value {
        Value::Array(items) => Value::Array(items.iter().map(lists_sorted).collect()),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, held)| {
                    let mut held = lists_sorted(held);
                    if let Value::Array(items) = &mut held
                        && LISTS.iter().any(|list| key.to_string_lossy() == *list)
                    {
                        items.sort_by_cached_key(|item| json::stringify(item).ok());
                    }
                    (key.clone(), held)
                })
                .collect(),
        ),
        Value::String(text) if text.to_string_lossy().ends_with('\n') => {
            let text = text.to_string_lossy();
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_unstable();
            Value::from(lines.join("\n").as_str())
        }
        other => other.clone(),
    }
}

#[test]
#[allow(unsafe_code, clippy::disallowed_methods)]
fn recorded_cases_replay() {
    // Nothing of this machine's git settings may shape a result, as when the cases were recorded.
    let own: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k.starts_with("GIT_"))
        .collect();
    // SAFETY: this binary has one test, and no other thread runs yet.
    unsafe {
        for key in own {
            std::env::remove_var(key);
        }
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    }
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("log.txt")).unwrap();
    let folder = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-workspace/W4-WS2"
    ));
    let mut files = vec![folder.join("cases.json")];
    if sb_replay::exists(folder.join("heldout.json")) {
        files.push(folder.join("heldout.json"));
    }
    if let Some(extra) = std::env::var_os("SB_HELD_OUT") {
        files.push(extra.into());
    }
    for file in files {
        let mut cases = sb_replay::load_here(&file).unwrap();
        assert!(!cases.is_empty(), "{}: no cases", file.display());
        for case in &mut cases {
            case.expect = in_file_order(case.expect.clone());
            if cfg!(windows)
                && let Outcome::Ok(recorded) = &mut case.expect
            {
                let text = json::stringify(recorded).unwrap().to_string();
                *recorded = json::parse(&slashed(&text)).unwrap();
            }
        }
        let report = sb_replay::replay(&cases, |case| in_file_order(run(case)));
        assert!(report.failed == 0, "{}: {report}", file.display());
    }
}
