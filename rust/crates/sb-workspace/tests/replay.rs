//! Cases recorded from the original (`fixtures/sb-workspace/W4-WS1/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `SB_HELD_OUT` names one more.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_proc::host::ErrorCode;
use sb_replay::{Case, Outcome, TempDir, object, to_number};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_workspace::agents::multi::capture_retention::*;
use sb_workspace::agents::multi::derived_build_output::is_derived_build_output;
use sb_workspace::agents::multi::kept_lease::*;
use sb_workspace::agents::multi::lease_code_index::*;
use sb_workspace::agents::multi::lease_commit_ledger::*;
use sb_workspace::agents::multi::lease_commit_list::*;
use sb_workspace::agents::multi::lease_copy_excludes::workspace_copy_excludes;
use sb_workspace::agents::multi::lease_head_guard::switched_lease_refusal;
use sb_workspace::agents::multi::lease_head_log::*;
use sb_workspace::agents::multi::lease_repository_top::is_below_repository_top;
use sb_workspace::agents::multi::lease_seed_revision::*;
use sb_workspace::agents::multi::lease_seed_sidecar::*;
use sb_workspace::agents::multi::lease_submodule_replay::*;
use sb_workspace::agents::multi::system_owned_path::*;
use sb_workspace::agents::multi::workspace_change_review::*;
use sb_workspace::agents::multi::workspace_commit_result::{
    SubmoduleReplay, WorkspaceCommitResult,
};
use sb_workspace::agents::multi::workspace_lease_manager::*;
use sb_workspace::agents::orchestrator::find_module_twin;
use sb_workspace::agents::unity_editor_lock::*;
use sb_workspace::tasks::background_executor_git::*;
use sb_workspace::tasks::publication::*;

const NOW: &str = "1790000000000";
static NULL: Value = Value::Null;

type Calls = Rc<RefCell<Vec<Value>>>;

// ---- values ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn b(v: bool) -> Value {
    Value::Bool(v)
}
/// As `JSON.stringify` will write it: the recording of a world went through it.
fn f(v: f64) -> Value {
    Value::Number(v)
}
fn n(v: usize) -> Value {
    f(v as f64)
}
fn arr<T>(items: impl IntoIterator<Item = T>, each: impl FnMut(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(each).collect())
}
fn list_of(items: Vec<Value>) -> Value {
    Value::Array(items)
}
fn strings(items: &[String]) -> Value {
    arr(items, |i| s(i))
}
fn opt<T>(v: Option<T>, each: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Null, each)
}
/// An object without the keys whose value is `undefined`.
fn some_keys(entries: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect::<Object>(),
    )
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn maybe_text(v: &Value) -> Option<String> {
    v.as_str().map(JsString::to_string_lossy)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn texts(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn maybe_texts(v: &Value, key: &str) -> Option<Vec<String>> {
    v.get(key).map(texts)
}

// ---- worlds ----------------------------------------------------------------------------------------
fn set_time(path: &str, seconds: f64) {
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs_f64(seconds);
    common::for_times(path)
        .set_times(
            std::fs::FileTimes::new()
                .set_accessed(when)
                .set_modified(when),
        )
        .unwrap();
}

fn parent(path: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
}

/// `git -C <root>/<first> <the rest>`, what it wrote; a world may hold a command that fails.
fn git(root: &str, words: &[String]) -> String {
    let (folder, args) = words.split_first().unwrap();
    let out = std::process::Command::new("git")
        .args(["-C", &format!("{root}/{folder}")])
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn build(root: &str, steps: &Value) {
    let at = |p: &Value| text(p).replace("$T", root);
    for step in list(steps) {
        if let Some(dir) = step.get("dir") {
            std::fs::create_dir_all(at(dir)).unwrap();
        } else if let Some(script) = step.get("mode") {
            sb_log::node_fs::set_mode(at(script), 0o755).unwrap();
        } else if let Some(words) = step.get("git") {
            let words: Vec<String> = list(words).iter().map(at).collect();
            git(root, &words);
        } else if let Some(link) = step.get("link") {
            parent(&at(link));
            let mut to = at(field(step, "to"));
            // The recording's folder outside the project is Unix's: Windows' own stands in.
            if cfg!(windows) && to == "/usr" {
                to = system_root();
            }
            sb_log::node_fs::symlink(&to, &at(link)).unwrap();
        } else {
            let file = at(field(step, "file"));
            parent(&file);
            // In a JSON file the root is written as JSON writes it.
            let inside = |p: &Value| match file.ends_with(".json") {
                true => text(p).replace("$T", &in_json(root)),
                false => at(p),
            };
            let content = step.get("text").map(inside).unwrap_or_default();
            std::fs::write(file, content).unwrap();
        }
    }
    for step in list(steps).iter().rev() {
        if let Some(when) = step.get("mtime") {
            let path = step.get("file").or_else(|| step.get("dir")).unwrap();
            set_time(&at(path), to_number(when));
        }
    }
}

fn system_root() -> String {
    std::env::var("SystemRoot").unwrap()
}

/// A link's target as the recording names it. On Windows Node stores an absolute target
/// resolved, so one written `$T/../x` reads back beside the root; and `/usr` is stood in for.
fn recorded_target(root: &str, to: String) -> String {
    if !cfg!(windows) {
        return to;
    }
    if to == system_root() {
        return "/usr".to_owned();
    }
    let beside = std::path::Path::new(root).parent().unwrap();
    match std::path::Path::new(&to).strip_prefix(beside) {
        Ok(rest) if !to.starts_with(root) => format!("$T/../{}", rest.display()),
        _ => to,
    }
}

fn tree(root: &str) -> Value {
    fn walk(root: &str, dir: &str, prefix: &str, out: &mut Vec<Value>) {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by_key(|n| n.encode_utf16().collect::<Vec<_>>());
        for name in names {
            let full = format!("{dir}/{name}");
            let rel = format!("{prefix}{name}");
            let meta = std::fs::symlink_metadata(&full).unwrap();
            if meta.is_symlink() {
                let to = std::fs::read_link(&full).unwrap();
                let to = recorded_target(root, to.to_string_lossy().into_owned());
                out.push(list_of(vec![s(&format!("{rel} ->")), s(&to)]));
            } else if meta.is_dir() {
                out.push(list_of(vec![s(&format!("{rel}/")), Value::Null]));
                walk(root, &full, &format!("{rel}/"), out);
            } else {
                let body = std::fs::read(&full).unwrap();
                out.push(list_of(vec![s(&rel), s(&String::from_utf8_lossy(&body))]));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, "", &mut out);
    list_of(out)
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

/// The eight hex digits of a random name, as the recording writes them.
fn mask_random(text: &str) -> String {
    const STAGING: &str = r"staging/[0-9a-f]{8}/[0-9a-f]{8}\.part";
    let mut staged = sb_js::Regex::new(STAGING, "g").unwrap();
    let mut folder = sb_js::Regex::new(r"staging/[0-9a-f]{8}(?=[/'])", "g").unwrap();
    let mut temporary = sb_js::Regex::new(r"\.json\.[0-9a-f]{8}\.tmp", "g").unwrap();
    let out = staged.replace(text, "staging/$$U/$$U.part").unwrap();
    let out = folder.replace(&out, "staging/$$U").unwrap();
    temporary.replace(&out, ".json.$$U.tmp").unwrap()
}

fn mask(value: &Value, root: &str, now: &str) -> Value {
    let text = json::stringify(value).unwrap().to_string();
    let text = mask_random(&without_root(&text, root)).replace(now, NOW);
    json::parse(&text).unwrap()
}

// ---- the runner and the index ----------------------------------------------------------------------
fn runner(script: &Value, calls: &Calls, root: &str) -> WorkspaceCommandRunner {
    let queue: RefCell<VecDeque<Value>> = RefCell::new(list(script).iter().cloned().collect());
    let calls = calls.clone();
    let root = root.to_owned();
    Rc::new(move |p: WorkspaceCommandParams| {
        calls.borrow_mut().push(list_of(vec![
            s(&p.command),
            strings(&p.args),
            s(&p.cwd),
            f(p.timeout_ms),
            opt(p.max_output, f),
        ]));
        let answer = queue
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| object([("exitCode", f(1.0))]));
        let out = |key: &str| {
            answer
                .get(key)
                .map(text)
                .unwrap_or_default()
                .replace("$T", &root)
        };
        let result = match answer.get("reject") {
            Some(why) => Err(AppError::new(text(why))),
            None => Ok(WorkspaceCommandResult {
                stdout: out("stdout"),
                stderr: out("stderr"),
                exit_code: answer.get("exitCode").map_or(0.0, to_number) as i64,
                timed_out: false,
                duration_ms: 1.0,
            }),
        };
        Box::pin(async move { result })
    })
}

struct FakeIndex {
    calls: Calls,
    fail: Vec<String>,
}

impl FakeIndex {
    fn fails(&self, file: &str) -> bool {
        // The names the world fails are written with `/`.
        let named = file.replace(std::path::MAIN_SEPARATOR, "/");
        self.fail.iter().any(|f| named.ends_with(f))
    }
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for FakeIndex {
    async fn index_file(&self, file: &str, content: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(list_of(vec![s("index"), s(file), s(content)]));
        if self.fails(file) {
            return Err(AppError::new(format!("provider down for {file}")));
        }
        Ok(())
    }
    async fn remove_file(&self, file: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(list_of(vec![s("remove"), s(file)]));
        if self.fails(file) {
            return Err(AppError::new("locked"));
        }
        Ok(())
    }
}

fn fake_index(calls: &Calls, fail: Vec<String>) -> CodeIndex {
    Rc::new(FakeIndex {
        calls: calls.clone(),
        fail,
    })
}

struct SlowIndex {
    calls: Calls,
    stuck: sb_rt::Task<()>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for SlowIndex {
    async fn index_file(&self, file: &str, _content: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(list_of(vec![s("start"), s(file)]));
        self.stuck.clone().await;
        self.calls
            .borrow_mut()
            .push(list_of(vec![s("end"), s(file)]));
        Ok(())
    }
    async fn remove_file(&self, _file: &str) -> Result<(), AppError> {
        Ok(())
    }
}

// ---- results ---------------------------------------------------------------------------------------
fn verdict(v: PublicationVerdict) -> Value {
    some_keys(vec![
        ("loss", v.loss.as_deref().map(s)),
        ("note", v.note.as_deref().map(s)),
    ])
}

fn lease_commit(c: &LeaseCommit) -> Value {
    object([
        ("sha", s(&c.sha)),
        ("authorName", s(&c.author_name)),
        ("authorEmail", s(&c.author_email)),
        ("message", s(&c.message)),
    ])
}

fn head_move(m: &HeadMove) -> Value {
    object([
        ("sha", s(&m.sha)),
        ("authorEmail", s(&m.author_email)),
        ("subject", s(&m.subject)),
    ])
}

fn submodule(r: &SubmoduleReplay) -> Value {
    some_keys(vec![
        ("path", Some(s(&r.path))),
        ("replayed", Some(f(r.replayed))),
        ("note", r.note.as_deref().map(s)),
    ])
}

fn diff(e: &LeaseDiffEntry) -> Value {
    object([
        ("mode", s(&e.mode)),
        ("sha", s(&e.sha)),
        ("status", s(&e.status)),
        ("path", s(&e.path)),
        ("submodule", b(e.submodule)),
    ])
}

fn stamps(map: &SeedMap) -> Value {
    let js_number = |v: f64| s(&sb_js::number::number_to_string(v));
    arr(map, |(k, v)| {
        list_of(vec![
            s(k),
            js_number(v.m),
            js_number(v.s),
            js_number(v.c),
            b(v.absent),
            v.h.as_deref().map_or(Value::Null, s),
        ])
    })
}

fn seed(read: &PersistedLeaseSeed) -> Value {
    object([
        ("seedHead", opt(read.seed_head.as_deref(), s)),
        ("leaseSeed", stamps(&read.lease_seed)),
        ("sourceSeed", stamps(&read.source_seed)),
        (
            "baseline",
            opt(read.baseline.as_ref(), |base| {
                object([
                    ("commit", s(&base.commit)),
                    ("submodules", base.submodules.clone()),
                ])
            }),
        ),
        ("revisionUnrecorded", b(read.revision_unrecorded)),
    ])
}

fn preview(p: &UndoPreview) -> Value {
    let entry = |e: &UndoEntryPreview| {
        some_keys(vec![
            ("path", Some(s(&e.path))),
            ("action", Some(s(e.action.as_str()))),
            ("state", Some(s(e.state.as_str()))),
            ("detail", e.detail.as_deref().map(s)),
            ("bytes", e.bytes.map(f)),
        ])
    };
    let history = |h: &UndoHistoryPreview| {
        some_keys(vec![
            ("base", Some(s(&h.base))),
            ("head", Some(s(&h.head))),
            ("commits", Some(n(h.commits))),
            ("state", Some(s(h.state.as_str()))),
            ("detail", h.detail.as_deref().map(s)),
        ])
    };
    some_keys(vec![
        ("reviewId", Some(s(&p.review_id))),
        ("status", Some(s(p.status.as_str()))),
        ("label", p.label.as_ref().map(js)),
        ("createdAt", Some(f(p.created_at))),
        ("entries", Some(arr(&p.entries, entry))),
        ("ready", Some(n(p.ready))),
        ("changedSince", Some(n(p.changed_since))),
        ("unrecoverable", Some(n(p.unrecoverable))),
        ("alreadyUndone", Some(n(p.already_undone))),
        ("history", Some(opt(p.history.as_ref(), history))),
        ("complete", Some(b(p.complete))),
    ])
}

fn undone(r: &UndoResult) -> Value {
    some_keys(vec![
        ("reviewId", Some(s(&r.review_id))),
        ("status", Some(s(r.status.as_str()))),
        ("restored", Some(strings(&r.restored))),
        ("deleted", Some(strings(&r.deleted))),
        ("kept", Some(strings(&r.kept))),
        ("failed", Some(strings(&r.failed))),
        ("historyMoved", Some(b(r.history_moved))),
        ("reason", r.reason.as_ref().map(js)),
        ("leftOver", Some(strings(&r.left_over))),
    ])
}

fn review(r: &ChangeReviewRecord) -> Value {
    r.to_value()
}

fn outcome_of(o: &RecordedDecisionOutcome) -> Value {
    some_keys(vec![
        ("version", Some(f(1.0))),
        ("reviewId", Some(s(&o.review_id))),
        ("at", Some(f(o.at))),
        (
            "decisions",
            Some(arr(&o.decisions, |d| {
                d.raw.clone().map_or_else(
                    || object([("path", s(&d.path)), ("decision", s(d.decision.as_str()))]),
                    Value::Object,
                )
            })),
        ),
        ("onBlocked", o.on_blocked.map(|b| s(b.as_str()))),
        (
            "response",
            (o.response != Value::Undefined).then(|| o.response.clone()),
        ),
    ])
}

// ---- inputs ----------------------------------------------------------------------------------------
fn commit_result(v: &Value) -> WorkspaceCommitResult {
    let all = |key: &str| maybe_texts(v, key).unwrap_or_default();
    WorkspaceCommitResult {
        written: all("written"),
        conflicts: all("conflicts"),
        refused_system_owned: None,
        refused_framework_package: None,
        removed: all("removed"),
        deleted: all("deleted"),
        failed: all("failed"),
        conflicts_quarantined_under: None,
        quarantined: 0.0,
        captures_pruned: None,
        commits_replayed: None,
        change_review: None,
    }
}

fn blocked(v: &Value) -> Option<OnBlocked> {
    match maybe_text(v)?.as_str() {
        "skip" => Some(OnBlocked::Skip),
        "refuse" => Some(OnBlocked::Refuse),
        _ => None,
    }
}

fn change(v: &Value) -> ReviewedChange {
    let action = match text(field(v, "action")).as_str() {
        "restore" => UndoAction::Restore,
        "delete" => UndoAction::Delete,
        _ => UndoAction::RestoreDeleted,
    };
    let mut out = ReviewedChange::new(text(field(v, "path")), action);
    out.published_hash = v.get("publishedHash").map(text);
    out.published_stamp = v.get("publishedStamp").map(|p| FileStamp {
        m: to_number(field(p, "m")),
        s: to_number(field(p, "s")),
        c: to_number(field(p, "c")),
    });
    out.previous_path = v.get("previousPath").map(text);
    out.previous_hash = v.get("previousHash").map(text);
    out.previous_bytes = v.get("previousBytes").map(to_number);
    // The order the recording built the object in, which the written record keeps.
    out.bytes_before_hash = out.previous_bytes.is_some();
    out
}

fn record_input(v: &Value) -> RecordChangeReviewInput {
    let js_text = |key: &str| v.get(key).and_then(Value::as_str).cloned();
    RecordChangeReviewInput {
        project_root: text(field(v, "projectRoot")),
        review_id: text(field(v, "reviewId")),
        lease_id: js_text("leaseId").unwrap(),
        label: js_text("label"),
        task_id: js_text("taskId"),
        changes: list(field(v, "changes")).iter().map(change).collect(),
        history: v.get("history").map(|h| ReviewedHistory {
            base: text(field(h, "base")),
            head: text(field(h, "head")),
            commits: texts(field(h, "commits")),
            paths: texts(field(h, "paths")),
            raw: None,
        }),
    }
}

// ---- operations in a world -------------------------------------------------------------------------
async fn in_world(
    op: String,
    args: Vec<Value>,
    root: String,
    calls: Calls,
) -> Result<Value, String> {
    let a = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let t = |i: usize| text(&a(i));
    let run = |i: usize| runner(&a(i), &calls, &root);
    let say = |e: sb_workspace::Error| e.to_string();
    let lease = |v: &Value| KeptLease {
        path: text(field(v, "path")),
        lease_root: text(field(v, "leaseRoot")),
    };
    Ok(match op.as_str() {
        "shed" => {
            let names = (a(1) != Value::Null).then(|| texts(&a(1)));
            let r = shed_kept_lease(&lease(&a(0)), names.as_deref()).map_err(say)?;
            some_keys(vec![
                ("removed", Some(strings(&r.removed))),
                ("skipped", r.skipped.as_deref().map(s)),
            ])
        }
        "keep-lease" => {
            let fields: sb_log::Meta = [
                ("why", sb_log::MetaValue::from("x")),
                ("cachesDropped", sb_log::MetaValue::from(1.0)),
            ]
            .into_iter()
            .collect();
            keep_lease_for_salvage(&lease(&a(0)), &t(1), fields);
            Value::Null
        }
        "prune" => {
            let r = prune_capture_entries(&root, to_number(&a(0)) as usize).map_err(say)?;
            object([
                ("removed", f(r.removed)),
                ("bytes", f(r.bytes)),
                ("kept", f(r.kept)),
                ("unmarked", f(r.unmarked)),
            ])
        }
        "mark" => {
            mark_capture_entry(&root, &t(0));
            Value::Null
        }
        "twin" => opt(find_module_twin(&root, &t(0)).as_deref(), s),
        "check-path" => b(is_system_owned_check_path(
            &t(0),
            maybe_text(&a(1)).as_deref(),
        )),
        "ledger" => {
            let shown = || {
                opt(read_lease_ledger(&root), |l: LinkedHashSet<String>| {
                    arr(l, |i| s(&i))
                })
            };
            let before = shown();
            append_lease_ledger(&root, &texts(&a(0)));
            list_of(vec![before, shown()])
        }
        "deletion" => opt(
            system_owned_deletion_reason(run(1), root.clone(), t(0))
                .await
                .map_err(say)?
                .as_deref(),
            s,
        ),
        "commit-read" => opt(read_commit_ledger(&format!("{root}/l")), |l| {
            object([
                ("startedAt", f(l.started_at)),
                ("sourceRoot", s(&l.source_root)),
                ("planned", strings(&l.planned)),
            ])
        }),
        "commit-write" => {
            let v = a(0);
            let ledger = LeaseCommitLedger {
                started_at: to_number(field(&v, "startedAt")),
                source_root: text(field(&v, "sourceRoot")),
                planned: texts(field(&v, "planned")),
            };
            write_commit_ledger(&format!("{root}/l"), &ledger);
            write_commit_ledger(&format!("{root}/no/dir/l"), &ledger);
            Value::Null
        }
        "commit-clear" => {
            for name in ["l", "d", "none"] {
                clear_commit_ledger(&format!("{root}/{name}"));
            }
            Value::Null
        }
        "seed" => opt(read_lease_seed(&format!("{root}/l")), |read| {
            write_lease_seed(&format!("{root}/w/x"), &read);
            seed(&read)
        }),
        "read-head" => opt(read_head(run(1), t(0)).await.as_deref(), s),
        "list-commits" => {
            let unreadable = Rc::new(Cell::new(0_usize));
            let count = unreadable.clone();
            let on: OnUnreadable = Rc::new(move || count.set(count.get() + 1));
            let commits = list_lease_commits(run(2), t(0), 1000.0, maybe_text(&a(1)), Some(on))
                .await
                .map_err(say)?;
            list_of(vec![arr(&commits, lease_commit), n(unreadable.get())])
        }
        "preserve" => {
            let done: HashSet<String> = texts(&a(3)).into_iter().collect();
            b(preserve_lease_commits(run(4), t(0), t(1), 500.0, maybe_text(&a(2)), done).await)
        }
        "read-baseline" => opt(
            read_lease_baseline(run(1), t(0), 700.0)
                .await
                .map_err(say)?,
            |base| object([("commit", s(&base.commit)), ("submodules", base.submodules)]),
        ),
        "submodule-paths" => strings(
            &list_submodule_paths(run(1), t(0), 100.0)
                .await
                .map_err(say)?,
        ),
        "head-log" => arr(
            &read_head_log(run(1), t(0), 100.0).await.map_err(say)?,
            head_move,
        ),
        "all-made" => b(all_made_in(run(2), t(0), texts(&a(1)), 100.0)
            .await
            .map_err(say)?),
        "holds-own" => b(lease_holds_only_its_own(run(3), t(0), t(1), t(2), 100.0)
            .await
            .map_err(say)?),
        "switched" => {
            let v = a(2);
            let base = (v != Value::Null).then(|| LeaseBaseline {
                commit: text(field(&v, "commit")),
                submodules: field(&v, "submodules").clone(),
            });
            opt(
                switched_lease_refusal(run(3), t(0), t(1), base, 100.0)
                    .await
                    .map_err(say)?
                    .as_deref(),
                s,
            )
        }
        "hash-paths" => {
            let map: LinkedHashMap<String, Option<String>> =
                hash_lease_paths(run(2), t(0), texts(&a(1)), 100.0)
                    .await
                    .map_err(say)?;
            arr(map, |(k, v)| list_of(vec![s(&k), opt(v.as_deref(), s)]))
        }
        "commit-diffs" => {
            let commits = list(&a(1))
                .iter()
                .map(|c| LeaseCommit {
                    sha: text(field(c, "sha")),
                    author_name: text(field(c, "authorName")),
                    author_email: text(field(c, "authorEmail")),
                    message: text(field(c, "message")),
                })
                .collect();
            let map = read_commit_diffs(run(2), t(0), commits, 100.0)
                .await
                .map_err(say)?;
            arr(map, |(k, v)| {
                list_of(vec![s(&k), opt(v, |v| arr(&v, diff))])
            })
        }
        "seeded-revision" => {
            let stamp = |m, s, c| SeedStamp {
                m,
                s,
                c,
                absent: false,
                h: None,
            };
            let mut lease_seed = SeedMap::new();
            for rel in texts(&a(4)) {
                lease_seed.insert(rel, stamp(1.0, 2.0, 3.0));
            }
            let mut source = SeedMap::new();
            source.insert("kept".to_owned(), stamp(1.0, 1.0, 1.0));
            source.insert("d.cs".to_owned(), stamp(5.0, 5.0, 5.0));
            let source = Rc::new(RefCell::new(source));
            let lease = SeededLease {
                source_root: t(0),
                workspace_path: t(1),
                worktree: a(2) == Value::Bool(true),
                taken_from: maybe_text(&a(3)),
                lease_seed: Rc::new(lease_seed),
                source_seed: source.clone(),
            };
            let head = seeded_revision(run(5), lease).await.map_err(say)?;
            let after = arr(source.borrow().iter(), |(k, v)| {
                list_of(vec![
                    s(k),
                    f(v.m),
                    f(v.s),
                    s(&sb_js::number::number_to_string(v.c)),
                ])
            });
            list_of(vec![opt(head.as_deref(), s), after])
        }
        "seed-verdict" => s(
            seed_head_verdict(run(4), t(0), maybe_text(&a(1)), t(2), t(3))
                .await
                .as_str(),
        ),
        "replay-submodules" => {
            let baselines = a(2).as_object().cloned();
            arr(
                &replay_submodule_commits(run(3), t(0), t(1), 100.0, baselines)
                    .await
                    .map_err(say)?,
                submodule,
            )
        }
        "below-top" => b(is_below_repository_top(&t(0)).map_err(say)?),
        "index-changed" => {
            let index = fake_index(&calls, texts(&a(2)));
            index_changed_files(
                Some(index),
                t(0),
                texts(&a(1)),
                LEASE_PUBLICATION,
                INDEX_WAIT_MS,
            )
            .await;
            Value::Null
        }
        "index-published" => {
            let result = commit_result(&a(2));
            let paths = published_paths(&result);
            let index = fake_index(&calls, Vec::new());
            index_published_files(Some(index), t(0), t(1), result, INDEX_WAIT_MS).await;
            strings(&paths)
        }
        "index-run" => {
            let off = register_checkout_code_index(&t(0), fake_index(&calls, Vec::new()));
            index_run_file_changes(t(1), texts(&a(2)), FILE_TOOL_INDEX_WAIT_MS).await;
            off();
            index_run_file_changes(t(1), texts(&a(2)), FILE_TOOL_INDEX_WAIT_MS).await;
            Value::Null
        }
        "index-slow" => {
            let stuck: sb_rt::Task<()> = sb_rt::Task::pending();
            let index: CodeIndex = Rc::new(SlowIndex {
                calls: calls.clone(),
                stuck: stuck.clone(),
            });
            let files = vec!["a.cs".to_owned(), "e.cs".to_owned()];
            index_changed_files(Some(index), t(0), files, RUN_FILE_TOOL, 10.0).await;
            calls.borrow_mut().push(list_of(vec![s("returned")]));
            stuck.settle(());
            sb_rt::idle().await;
            Value::Null
        }
        "root-git" => {
            let args = texts(&a(2));
            let one = |i: usize| args.get(i).cloned().unwrap_or_default();
            let done = match t(0).as_str() {
                "run" => git_at_root(t(1), args).await.map(|out| s(&out)),
                "branches" => list_integration_branches(t(1)).await.map(|l| strings(&l)),
                "changed" => files_changed_between(t(1), one(0), one(1))
                    .await
                    .map(|l| strings(&l)),
                _ => merge_delivered_branch(t(1), one(0))
                    .await
                    .map(|()| Value::Null),
            };
            let done = done.unwrap_or_else(|e| {
                let code = match &e {
                    sb_workspace::Error::Git { code, .. } => match code {
                        ErrorCode::Exit(code) => f(*code as f64),
                        ErrorCode::Name(name) => s(name),
                        ErrorCode::Null => Value::Null,
                    },
                    _ => Value::Null,
                };
                object([("code", code), ("message", s(&e.to_string()))])
            });
            let after = |words: &str| {
                let words: Vec<String> = words.split(' ').map(str::to_owned).collect();
                s(&git(&root, &words))
            };
            list_of(vec![
                done,
                after("r status --porcelain"),
                after("r log --topo-order --format=%s"),
            ])
        }
        "preview" => {
            let opts = UndoOptions {
                runner: Some(run(2)),
                ..UndoOptions::default()
            };
            opt(
                preview_undo(t(0), t(1), opts).await.map_err(say)?.as_ref(),
                preview,
            )
        }
        "undo" => {
            let opts = UndoOptions {
                runner: Some(run(3)),
                on_blocked: blocked(&a(2)),
                ..UndoOptions::default()
            };
            // The recording registers the index of the world only for the sampled cases.
            let off = (t(1) == "r1" && root_has_review(&root))
                .then(|| register_checkout_code_index(&root, fake_index(&calls, Vec::new())));
            let result = apply_undo(t(0), t(1), opts).await;
            if let Some(off) = off {
                off();
            }
            undone(&result.map_err(say)?)
        }
        "undo-locked" => {
            let held = acquire_project_write_lock(&t(0), LockOptions::default()).await;
            let opts = UndoOptions {
                lock_timeout_ms: Some(0.0),
                ..UndoOptions::default()
            };
            let result = apply_undo(t(0), "r1".to_owned(), opts).await;
            held.release();
            undone(&result.map_err(say)?)
        }
        "read-record" => {
            let read = opt(read_change_review(&t(0), &t(1)).as_ref(), review);
            let answer = list_of(vec![object([("stdout", s(&"b".repeat(40)))])]);
            let opts = UndoOptions {
                runner: Some(runner(&answer, &calls, &root)),
                ..UndoOptions::default()
            };
            let previewed = match preview_undo(t(0), t(1), opts).await {
                Ok(p) => opt(p.as_ref(), preview),
                Err(e) => s(&e.to_string()),
            };
            let kept = keep_changes(&t(0), &t(1)).map_err(say)?;
            list_of(vec![read, previewed, opt(kept.as_ref(), review)])
        }
        "record" => {
            let input = record_input(&a(0));
            let project = input.project_root.clone();
            let made = opt(record_change_review(input).as_ref(), review);
            let ids = arr(list_change_reviews(&project), |r| s(&r.review_id));
            list_of(vec![made, ids])
        }
        "manage" => {
            let (project, id) = (t(0), t(1));
            let kept = if a(3) == Value::Bool(true) {
                keep_changes_exclusive(project.clone(), id.clone()).await
            } else {
                keep_changes(&project, &id)
            }
            .map_err(say)?;
            let pruned = prune_change_reviews(&project, to_number(&a(2)) as usize).map_err(say)?;
            let discarded = match discard_change_review(&project, &id) {
                Ok(()) => Value::Null,
                Err(e) => s(&e.to_string()),
            };
            let ids = arr(list_change_reviews(&project), |r| s(&r.review_id));
            list_of(vec![opt(kept.as_ref(), review), n(pruned), discarded, ids])
        }
        "decision" => {
            let v = a(0);
            let decisions = list(field(&v, "decisions"))
                .iter()
                .map(|d| RecordedDecision {
                    path: text(field(d, "path")),
                    decision: if text(field(d, "decision")) == "keep" {
                        Decision::Keep
                    } else {
                        Decision::Undo
                    },
                    raw: None,
                })
                .collect();
            let outcome = RecordedDecisionOutcome {
                review_id: text(field(&v, "reviewId")),
                at: to_number(field(&v, "at")),
                decisions,
                on_blocked: blocked(field(&v, "onBlocked")),
                response: v.get("response").cloned().unwrap_or(Value::Undefined),
            };
            write_decision_outcome(&root, &outcome).map_err(say)?;
            opt(
                read_decision_outcome(&root, &outcome.review_id).as_ref(),
                outcome_of,
            )
        }
        "decision-read" => opt(read_decision_outcome(&root, &t(0)).as_ref(), outcome_of),
        other => panic!("no operation {other}"),
    })
}

fn root_has_review(root: &str) -> bool {
    Path::new(&format!("{root}/.strada/lease-changes/r1/review.json")).exists()
}

// ---- the queue -------------------------------------------------------------------------------------
async fn editor_queue() -> Value {
    let calls: Rc<RefCell<Vec<String>>> = Rc::default();
    let gates: Rc<RefCell<VecDeque<sb_rt::Task<()>>>> = Rc::default();
    let hold = |tag: &'static str, fail: bool| {
        let (calls, gates) = (calls.clone(), gates.clone());
        sb_rt::start(async move {
            let inner = (calls.clone(), gates.clone());
            let waited = calls.clone();
            let out: Result<&str, String> = with_unity_editor_lock(
                format!("unity_{tag}"),
                move || async move {
                    let (calls, gates) = inner;
                    calls.borrow_mut().push(format!("enter {tag}"));
                    let gate: sb_rt::Task<()> = sb_rt::Task::pending();
                    gates.borrow_mut().push_back(gate.clone());
                    gate.await;
                    calls.borrow_mut().push(format!("leave {tag}"));
                    if fail {
                        Err(format!("{tag} crashed"))
                    } else {
                        Ok(tag)
                    }
                },
                Some(Box::new(move |w: UnityEditorWait| {
                    waited
                        .borrow_mut()
                        .push(format!("waited {tag} behind {}", w.behind));
                })),
            )
            .await;
            calls.borrow_mut().push(match out {
                Ok(v) => format!("got {v}"),
                Err(e) => format!("err {e}"),
            });
        })
    };
    let step = || async {
        for _ in 0..5 {
            sb_rt::sleep(0.0).await;
        }
    };
    let open = || gates.borrow_mut().pop_front().unwrap().settle(());
    let a = hold("a", true);
    let b_ = hold("b", false);
    step().await;
    let c = hold("c", false);
    step().await;
    open();
    step().await;
    let d = hold("d", false);
    open();
    step().await;
    open();
    step().await;
    open();
    for task in [a, b_, c, d] {
        task.await;
    }
    let e = hold("e", false);
    step().await;
    open();
    e.await;
    let seen = calls.borrow().clone();
    arr(&seen, |c| s(c))
}

// ---- dispatch --------------------------------------------------------------------------------------
fn log_entries(mark: &str) -> Value {
    let all = sb_log::get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    arr(&all[from..], |e| {
        list_of(vec![
            s(e.level.name()),
            js(&e.message),
            opt(e.meta.clone(), Value::Object),
        ])
    })
}

fn run(case: &Case) -> Outcome {
    let input = list(&case.input).to_vec();
    let op = case.op.clone();
    let a = |i: usize| input.get(i).cloned().unwrap_or(Value::Null);
    match op.as_str() {
        "derived" => {
            let p = text(&a(0));
            match (is_derived_build_output(&p), is_recording_artifact(&p)) {
                (Ok(x), Ok(y)) => Outcome::ok(list_of(vec![b(x), b(y)])),
                (Err(e), _) | (_, Err(e)) => e.into(),
            }
        }
        "judge" => {
            let raw = a(0);
            let result = LeaseCommitResult {
                written: maybe_texts(&raw, "written"),
                conflicts: maybe_texts(&raw, "conflicts"),
                removed: maybe_texts(&raw, "removed"),
                failed: maybe_texts(&raw, "failed"),
                quarantined: raw.get("quarantined").map(to_number),
            };
            let owned: Option<LinkedHashSet<String>> =
                (a(1) != Value::Null).then(|| texts(&a(1)).into_iter().collect());
            match judge_publication(&result, owned.as_ref()) {
                Ok(v) => Outcome::ok(verdict(v)),
                Err(e) => Outcome::error("Error", e.to_string()),
            }
        }
        "editor" => Outcome::ok(b(is_unity_editor_exclusive_tool(&text(&a(0))))),
        "review-id" => Outcome::ok(b(is_review_id(&text(&a(0))))),
        "wrote" => match wrote_a_commit(&text(&a(0))) {
            Ok(v) => Outcome::ok(b(v)),
            Err(e) => e.into(),
        },
        "excludes" => {
            let value = maybe_text(&a(0));
            Outcome::ok(strings(&workspace_copy_excludes(&|_| value.clone())))
        }
        "reflog-env" => {
            let env = maybe_text(&a(0))
                .map(|v| vec![("GIT_CONFIG_COUNT".to_owned(), Some(v))])
                .unwrap_or_default();
            let entries = reflog_env(env);
            Outcome::ok(arr(
                entries.iter().filter(|(k, _)| k.starts_with("GIT_CONFIG")),
                |(k, v)| list_of(vec![s(k), opt(v.as_deref(), s)]),
            ))
        }
        "editor-queue" => Outcome::ok(sb_rt::run(editor_queue()).unwrap()),
        _ => {
            let dir = TempDir::new().unwrap();
            let root = dir.path();
            let world = a(0);
            build(&root, &world);
            let args = json::parse(
                &json::stringify(&a(1))
                    .unwrap()
                    .to_string()
                    .replace("$T", &in_json(&root)),
            )
            .unwrap();
            let args = args.as_array().map(<[Value]>::to_vec).unwrap_or_default();
            let calls: Calls = Rc::default();
            thread_local!(static MARK: Cell<usize> = const { Cell::new(0) });
            let mark = format!("case mark {}", MARK.replace(MARK.get() + 1));
            sb_log::log!(Debug, mark.as_str());
            let seen = calls.clone();
            let (op2, root2) = (op.clone(), root.clone());
            let (result, now) = sb_rt::run(async move {
                // A real command takes real time, and its timeout is a timer.
                if op2 != "root-git" {
                    sb_rt::use_virtual_time();
                }
                let now = sb_js::number::number_to_string(sb_rt::date_now());
                (in_world(op2, args, root2, seen).await, now)
            })
            .unwrap();
            let result = match result {
                Ok(v) => object([("ok", v)]),
                Err(message) => object([("err", s(&message))]),
            };
            let files = if FILE_OPS.contains(&op.as_str()) {
                tree(&root)
            } else {
                Value::Null
            };
            let out = object([
                ("result", result),
                ("calls", list_of(calls.borrow().clone())),
                ("log", log_entries(&mark)),
                ("files", files),
            ]);
            Outcome::Ok(mask(&out, &root, &now))
        }
    }
}

const FILE_OPS: &[&str] = &[
    "shed",
    "keep-lease",
    "prune",
    "mark",
    "ledger",
    "commit-write",
    "commit-clear",
    "seed",
    "undo",
    "read-record",
    "record",
    "manage",
    "decision",
];

/// Cases whose expected words are the machine's: the installed git's, or a message that quotes a
/// temporary path.
fn holds_system_words(case: &sb_replay::Case) -> bool {
    case.op == "root-git" || format!("{:?}", case.expect).contains("without null bytes")
}

/// Cases whose recorded answers only a Unix system gives, the original being asked: each is
/// listed in `sb-proc/RECORD-W10-WIN1.md`.
fn only_unix(case: &sb_replay::Case) -> bool {
    let recorded = match &case.expect {
        Outcome::Ok(v) => json::stringify(v).unwrap().to_string(),
        _ => String::new(),
    };
    // A file name with a newline in it, which Windows refuses.
    case.name == "root-git-changed"
        // A folder's size is 4096 bytes there and none on Windows.
        || recorded.contains(r#""bytes":4096"#)
        // Windows refuses to copy a folder with `EPERM`.
        || recorded.contains("EISDIR: illegal operation on a directory, copyfile")
        // The seed's names have `/`, which nothing compares equal to where `sep` is `\`.
        || (case.op == "seeded-revision" && recorded.contains(r#".cs",-1,-1,"NaN""#))
        // A `\` in a name is a separator there.
        || (case.op == "deletion"
            && case.input.as_array().is_some_and(|args| {
                args.get(1)
                    .and_then(Value::as_array)
                    .and_then(|call| call.first())
                    .and_then(Value::as_str)
                    .is_some_and(|path| path.to_string_lossy().contains('\\'))
            }))
}

/// What Node on Windows says where Linux says otherwise: a folder cannot be made below a file and
/// the error names the file; a rename is refused with other codes; and `rmSync` words a loop of links
/// as the system does.
const WINDOWS_WORDS: [(&str, &str); 6] = [
    // A link that leads to itself: `rmSync` words the system's own message, here
    // `ERROR_CANT_RESOLVE_FILENAME`.
    (
        "Too many levels of symbolic links",
        "The name of the file cannot be resolved by the system.",
    ),
    ("mkdir '$T/f/x'", "mkdir '$T/f'"),
    ("staging/$U')", "staging')"),
    (
        "ENAMETOOLONG: name too long, rename",
        "ENOENT: no such file or directory, rename",
    ),
    (
        "EISDIR: illegal operation on a directory, rename",
        "EPERM: operation not permitted, rename",
    ),
    (
        "ENOTEMPTY: directory not empty, rename",
        "EPERM: operation not permitted, rename",
    ),
];

/// A `\` in a name is a separator there, so the files afterwards hold the folders it names, each
/// before what is in it.
fn with_the_folders_of_the_names(recorded: &Value) -> Value {
    let Some(files) = recorded.get("files").and_then(Value::as_array) else {
        return recorded.clone();
    };
    let name = |entry: &Value| {
        let name = entry.as_array().and_then(|e| e.first()).map(text);
        let name = name.unwrap_or_default();
        name.strip_suffix(" ->")
            .unwrap_or_else(|| name.trim_end_matches('/'))
            .to_owned()
    };
    let mut all = files.to_vec();
    let mut have: LinkedHashSet<String> = files.iter().map(name).collect();
    for entry in files {
        let path = name(entry);
        for (at, _) in path.match_indices('/') {
            let folder = path.get(..at).unwrap_or_default();
            if have.insert(folder.to_owned()) {
                all.push(list_of(vec![s(&format!("{folder}/")), Value::Null]));
            }
        }
    }
    if all.len() == files.len() {
        return recorded.clone();
    }
    all.sort_by_key(|entry| {
        let parts = name(entry);
        let parts = parts.split('/').map(|part| part.encode_utf16().collect());
        parts.collect::<Vec<Vec<u16>>>()
    });
    let mut out = sb_js::json::Object::new();
    for (key, value) in recorded.as_object().into_iter().flat_map(|o| o.iter()) {
        let files = key.to_string_lossy() == "files";
        let value = if files {
            list_of(all.clone())
        } else {
            value.clone()
        };
        out.insert(key.clone(), value);
    }
    Value::Object(out)
}

fn replay_fixtures(system_words: bool) {
    // The logger is one per process.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("log.txt")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-workspace/W4-WS1");
    let mut files = vec![fixtures.join("cases.json"), fixtures.join("heldout.json")];
    files.extend(std::env::var_os("SB_HELD_OUT").map(Into::into));
    for file in files {
        let mut cases = sb_replay::load_here(&file).unwrap();
        cases.retain(|case| holds_system_words(case) == system_words);
        if cfg!(windows) {
            cases.retain(|case| !only_unix(case));
            for case in &mut cases {
                if let Outcome::Ok(recorded) = &mut case.expect {
                    let text = json::stringify(recorded).unwrap().to_string();
                    let text = WINDOWS_WORDS
                        .iter()
                        .fold(slashed(&text), |text, (here, there)| {
                            text.replace(here, there)
                        });
                    *recorded = with_the_folders_of_the_names(&json::parse(&text).unwrap());
                }
            }
        }
        // A file given by hand may hold one kind only.
        assert!(
            !cases.is_empty() || std::env::var_os("SB_HELD_OUT").is_some(),
            "{}: no cases",
            file.display()
        );
        let report = sb_replay::replay(&cases, run);
        if report.failed > 0 {
            // The report shows the first difference; every case that differs is named.
            let differ: Vec<&str> = cases
                .iter()
                .filter(|c| sb_replay::replay(std::slice::from_ref(*c), run).failed > 0)
                .map(|c| c.name.as_str())
                .collect();
            panic!("{}: {report}\ndiffer: {differ:?}", file.display());
        }
    }
}

#[test]
fn recorded_cases_replay() {
    replay_fixtures(false);
}

#[test]
fn recorded_cases_with_the_machines_words_replay() {
    replay_fixtures(true);
}
