//! `agents/write-judge.ts`: the judge of a write a chat request makes (ADR-017), deterministic,
//! no model.
//!
//! It approves what can be undone or adds nothing risky, and finds what cannot be undone or
//! reaches outside. What counts as a kept copy: in a leased run, the lease; otherwise git (the
//! working bytes are the ones committed at HEAD), or the task's own content. Anything that cannot
//! be shown to be one of these is not kept.

use crate::text::real_path;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::future::ready;
use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::path::{basename, dirname, is_absolute};
use sb_js::{ErrorKind, JsError, trim};
use sb_proc::agents::tools::shell_env_policy::{GIT_ENV_NAMES, build_shell_env};
use sb_proc::utils::process_runner::{RunOptions, run_process};
use sb_rt::common::path_containment::{NATIVE, is_at_or_inside, is_strictly_inside};
use sb_rt::{Owned, start};
use sb_security::security::dm_policy::{HistoryKind, history_shell_command};
use sha2::{Digest, Sha256};

use crate::text::{join, relative, resolve};

// ─── Limits ───────────────────────────────────────────────────────────────────

/// Existing files one task may change or delete before it is asked about. A yes covers as many
/// again.
pub const BULK_CHANGED_FILES: usize = 50;
/// Existing files one task may delete before it is asked about. A yes covers as many again.
pub const BULK_DELETED_FILES: usize = 15;
/// Yes answers in a row, in tasks that completed, before a kind is approved without asking.
pub const TRUST_SMALL_AFTER: usize = 3;
/// Yes answers in a row before the larger size is approved without asking.
pub const TRUST_LARGE_AFTER: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrustKind {
    UnkeptDelete,
    UnkeptOverwrite,
    LargeChange,
}

impl TrustKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnkeptDelete => "unkept-delete",
            Self::UnkeptOverwrite => "unkept-overwrite",
            Self::LargeChange => "large-change",
        }
    }

    /// `isTrustKind(kind)`, with the kind it names.
    pub fn parse(kind: &str) -> Option<Self> {
        [Self::UnkeptDelete, Self::UnkeptOverwrite, Self::LargeChange]
            .into_iter()
            .find(|k| k.as_str() == kind)
    }

    /// `TRUST_SIZES[kind]`: files per task each earned level covers.
    pub fn sizes(self) -> TrustSizes {
        let size = |files, deleted| TrustSize { files, deleted };
        let (small, large) = match self {
            Self::UnkeptDelete => (size(3, 3), size(10, 10)),
            Self::UnkeptOverwrite => (size(5, 0), size(20, 0)),
            Self::LargeChange => (size(150, 40), size(400, 120)),
        };
        TrustSizes { small, large }
    }
}

pub fn is_trust_kind(kind: &str) -> bool {
    TrustKind::parse(kind).is_some()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrustSize {
    pub files: usize,
    pub deleted: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustSizes {
    pub small: TrustSize,
    pub large: TrustSize,
}

// ─── What is judged ───────────────────────────────────────────────────────────

/// What a task (with its retries, nodes and sub-agents) has written so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    /// Existing files changed or deleted, project-relative.
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    /// Files that were not there before the task wrote them.
    pub created: Vec<String>,
    /// Content the task wholly owns, by path: the hash it left there.
    pub own: Vec<(String, String)>,
    /// Large-change questions answered yes.
    pub windows: usize,
    /// Files already approved by trust, per kind.
    pub trusted: Vec<(TrustKind, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub tool: String,
    /// As the model sent it: reading a field of `null` throws.
    pub input: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JudgeContext {
    /// Where the run writes: the lease, or the project itself.
    pub root: String,
    /// The real project.
    pub source_root: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindingKind {
    Trust(TrustKind),
    /// Never earned: the kinds below are asked about every time.
    Push,
    History,
    Outward,
    DirectoryDelete,
    OutsideProject,
    Unrecognised,
}

impl FindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trust(kind) => kind.as_str(),
            Self::Push => "push",
            Self::History => "history",
            Self::Outward => "outward",
            Self::DirectoryDelete => "directory-delete",
            Self::OutsideProject => "outside-project",
            Self::Unrecognised => "unrecognised",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub kind: FindingKind,
    pub reason: String,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Project-relative, the same for every lease of the project.
    pub path: String,
    pub file: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Judged {
    pub findings: Vec<Finding>,
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    pub created: Vec<String>,
    /// Files whose content is the task's own once the call has succeeded.
    pub owned: Vec<Target>,
    /// The task's totals with this call, for the large-change limit.
    pub totals: TrustSize,
}

/// Tools that only read or add, or whose effect git or the vault keeps.
const ADDS_ONLY: [&str; 14] = [
    // Registered as writers; the file they name is only read.
    "rag_index",
    "code_quality",
    "git_commit",
    "vault_init",
    "vault_sync",
    "obsidian_append",
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
    "strada_create_service",
    "strada_create_controller",
    "strada_create_model",
    "strada_scaffold",
];

/// Browser actions that can submit to a site somebody else runs.
const BROWSER_ACTS: [&str; 5] = ["click", "type", "fill", "select", "evaluate"];

const PATH_FIELDS: [&str; 9] = [
    "path",
    "file_path",
    "filePath",
    "assetPath",
    "target",
    "targetPath",
    "destination",
    "old_path",
    "new_path",
];

/// `text(input[field])`.
fn text(input: &Value, field: &str) -> Result<String, JsError> {
    let kind = match input {
        Value::Null => "null",
        Value::Undefined => "undefined",
        _ => {
            return Ok(input
                .get(field)
                .and_then(Value::as_str)
                .map_or_else(String::new, |s| trim(&s.to_string_lossy()).to_owned()));
        }
    };
    Err(JsError {
        kind: ErrorKind::TypeError,
        message: format!("Cannot read properties of {kind} (reading '{field}')"),
    })
}

async fn stat(path: &str) -> Option<fs::Metadata> {
    ready(fs::metadata(path)).await.ok()
}

/// The real path of a file that may not exist yet.
///
/// The original calls itself for the parent. Here the climb is a loop, so a long path cannot
/// run out of stack, and each level still takes its `await` on the way back.
async fn real_target(path: String) -> String {
    let mut names = Vec::new();
    let mut current = path;
    let mut found = loop {
        if let Some(real) = ready(real_path(&current)).await {
            break real;
        }
        let parent = dirname(&current);
        if parent == current {
            break current;
        }
        names.push(basename(&current).to_owned());
        current = parent;
    };
    while let Some(name) = names.pop() {
        let parent = start(ready(found)).await;
        found = join(&[&parent, &name]);
    }
    found
}

/// `target` is a `GameObject`'s place in the scene in some tools and a file in others.
async fn names_a_file(root: String, raw: String) -> Result<bool, JsError> {
    if re!(r"\.[A-Za-z][A-Za-z0-9]{0,11}$", "").test(&raw)? {
        return Ok(true);
    }
    Ok(stat(&resolve(&[&root, &raw])).await.is_some())
}

async fn content_hash(file: String) -> Option<String> {
    let bytes = ready(fs::read(file)).await.ok()?;
    Some(
        Sha256::digest(bytes)
            .iter()
            .fold(String::new(), |mut hex, b| {
                let _ = write!(hex, "{b:02x}");
                hex
            }),
    )
}

async fn git(dir: String, args: Vec<String>) -> Option<String> {
    let source: Vec<(String, Option<String>)> = sb_log::runtime_paths::env_vars()
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                Some(v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let mut env: Vec<(String, Option<String>)> = build_shell_env(&source, GIT_ENV_NAMES)
        .env
        .into_iter()
        .map(|(k, v)| (k, Some(v)))
        .collect();
    let prompt = Some("0".to_owned());
    match env.iter_mut().find(|(k, _)| k == "GIT_TERMINAL_PROMPT") {
        Some((_, value)) => *value = prompt,
        None => env.push(("GIT_TERMINAL_PROMPT".to_owned(), prompt)),
    }
    let run = run_process(RunOptions {
        command: "git".to_owned(),
        args,
        cwd: dir,
        timeout_ms: 10_000.0,
        env: Some(env),
        max_output: None,
        signal: None,
    })
    .await
    .ok()?;
    (run.exit_code == 0).then(|| trim(&run.stdout).to_owned())
}

/// Whether git holds these exact bytes at HEAD. No repository, or any doubt, is no.
async fn git_keeps(file: String) -> bool {
    let name = format!("./{}", basename(&file));
    let dir = dirname(&file);
    let call = |args: &[&str]| {
        start(git(
            dir.clone(),
            args.iter().map(|a| (*a).to_owned()).collect(),
        ))
    };
    let committed = call(&["rev-parse", "--verify", "--quiet", &format!("HEAD:{name}")]).await;
    let Some(committed) = committed.filter(|c| !c.is_empty()) else {
        return false;
    };
    call(&["hash-object", "--", &name]).await == Some(committed)
}

#[derive(Clone)]
struct Roots {
    run: String,
    source: String,
    leased: bool,
}

/// Where a written path lands, or `None` when that is outside the project.
async fn target_of(roots: Roots, raw: String) -> Option<Target> {
    let mut file = start(real_target(resolve(&[&roots.run, &raw]))).await;
    // Under a lease the real checkout's path names the lease's twin.
    if roots.leased
        && is_absolute(&raw)
        && !is_at_or_inside(&roots.run, &file, &NATIVE)
        && is_at_or_inside(&roots.source, &file, &NATIVE)
    {
        file = join(&[&roots.run, &relative(&roots.source, &file)]);
    }
    is_strictly_inside(&roots.run, &file, &NATIVE).then(|| Target {
        path: relative(&roots.run, &file).replace(sb_js::path::SEP, "/"),
        file,
    })
}

/// A `Set`, in the order its items came.
#[derive(Default)]
struct OrderedSet {
    items: Vec<String>,
    seen: HashSet<String>,
}

impl OrderedSet {
    fn add(&mut self, item: &str) {
        if self.seen.insert(item.to_owned()) {
            self.items.push(item.to_owned());
        }
    }
}

#[derive(Default)]
struct Seen {
    findings: Vec<Finding>,
    changed: OrderedSet,
    deleted: OrderedSet,
    created: OrderedSet,
    owned: Vec<Target>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Write,
    Replace,
    Delete,
}

/// One call to [`judge_write`].
struct Judge {
    roots: Roots,
    own: HashMap<String, String>,
    ledger: Owned<Ledger>,
    seen: Owned<Seen>,
}

impl Judge {
    fn ask(&self, kind: FindingKind, reason: String, paths: Vec<String>) {
        self.seen.with(|s| {
            s.findings.push(Finding {
                kind,
                reason,
                paths,
            });
        });
    }

    /// Whether the content at this file can be got back after the call.
    async fn is_kept(self: Rc<Self>, target: Target, leased: bool) -> bool {
        if leased {
            return true;
        }
        if let Some(mine) = self.own.get(&target.path)
            && start(content_hash(target.file.clone())).await.as_ref() == Some(mine)
        {
            return true;
        }
        start(git_keeps(target.file)).await
    }

    /// One existing or new file a call writes over, moves or deletes. `Replace`: the call
    /// replaces the content, so what is left is the task's own. Returns whether the file's
    /// content was kept or new before the call.
    async fn touch(self: Rc<Self>, raw: String, action: Action, against: Roots) -> bool {
        if raw.is_empty() {
            return true; // the tool refuses a call with no path
        }
        let Some(target) = start(target_of(against.clone(), raw.clone())).await else {
            self.ask(
                FindingKind::OutsideProject,
                format!("{raw} is outside the project"),
                vec![raw],
            );
            return false;
        };
        let Some(found) = stat(&target.file).await else {
            self.seen.with(|s| {
                s.created.add(&target.path);
                if action != Action::Delete {
                    s.owned.push(target);
                }
            });
            return true;
        };
        if found.is_dir() {
            if action == Action::Delete {
                self.ask(
                    FindingKind::DirectoryDelete,
                    format!("deletes the directory {}", target.path),
                    vec![target.path],
                );
            }
            return action != Action::Delete;
        }
        let kept = start(self.clone().is_kept(target.clone(), against.leased)).await;
        if !self.ledger.with(|l| l.created.contains(&target.path)) {
            self.seen.with(|s| {
                s.changed.add(&target.path);
                if action == Action::Delete {
                    s.deleted.add(&target.path);
                }
            });
        }
        if !kept {
            let (kind, verb) = if action == Action::Delete {
                (TrustKind::UnkeptDelete, "deletes")
            } else {
                (TrustKind::UnkeptOverwrite, "overwrites")
            };
            self.ask(
                FindingKind::Trust(kind),
                format!("{verb} {}, which nothing keeps a copy of", target.path),
                vec![target.path.clone()],
            );
        }
        if action == Action::Replace || (action == Action::Write && kept) {
            self.seen.with(|s| s.owned.push(target));
        }
        kept
    }

    fn touch_in_run(self: &Rc<Self>, raw: String, action: Action) -> sb_rt::Task<bool> {
        start(self.clone().touch(raw, action, self.roots.clone()))
    }

    /// A file and, under Unity, the .meta that goes with it.
    async fn remove(self: Rc<Self>, raw: String) -> bool {
        let kept = self.touch_in_run(raw.clone(), Action::Delete).await;
        let meta = start(target_of(self.roots.clone(), format!("{raw}.meta"))).await;
        if let Some(meta) = meta
            && !self.roots.leased
            && stat(&meta.file).await.is_some()
            && !start(self.clone().is_kept(meta.clone(), false)).await
        {
            self.ask(
                FindingKind::Trust(TrustKind::UnkeptDelete),
                format!("deletes {}, which nothing keeps a copy of", meta.path),
                vec![meta.path],
            );
            return false;
        }
        kept
    }

    async fn operation(self: &Rc<Self>, operation: &Operation) -> Result<(), JsError> {
        let tool = operation.tool.as_str();
        let input = &operation.input;
        let or = |value: String, fallback: &str| {
            if value.is_empty() {
                fallback.to_owned()
            } else {
                value
            }
        };
        match tool {
            "git_push" => self.ask(FindingKind::Push, "pushes to a remote".to_owned(), vec![]),
            "git_reset" => self.ask(
                FindingKind::History,
                "resets the repository".to_owned(),
                vec![],
            ),
            "git_stash" => {
                let action = or(text(input, "action")?, "push");
                if !["push", "pop", "list"].contains(&action.as_str()) {
                    self.ask(
                        FindingKind::History,
                        format!("git stash {action} discards stashed work"),
                        vec![],
                    );
                }
            }
            "git_branch" => {
                let action = or(text(input, "action")?, "list");
                if !["list", "create", "checkout"].contains(&action.as_str()) {
                    self.ask(FindingKind::History, format!("git branch {action}"), vec![]);
                }
            }
            "shell_exec" => {
                // The local write review has already refused destructive commands.
                if let Some(outward) = history_shell_command(&text(input, "command")?, None)? {
                    let kind = match outward.kind {
                        HistoryKind::Push => FindingKind::Push,
                        HistoryKind::History => FindingKind::History,
                    };
                    self.ask(
                        kind,
                        format!("the command runs {}", outward.command),
                        vec![],
                    );
                }
            }
            "file_delete_directory" => {
                let path = text(input, "path")?;
                self.ask(
                    FindingKind::DirectoryDelete,
                    format!("deletes the directory {path}"),
                    vec![path],
                );
            }
            "file_delete" => {
                start(self.clone().remove(text(input, "path")?)).await;
            }
            "file_write" => {
                self.touch_in_run(text(input, "path")?, Action::Replace)
                    .await;
            }
            "file_edit" => {
                self.touch_in_run(text(input, "path")?, Action::Write).await;
            }
            "vault_write_note" => {
                // A note goes to the project itself, never to the lease: no review holds it.
                let source = Roots {
                    run: self.roots.source.clone(),
                    source: self.roots.source.clone(),
                    leased: false,
                };
                start(
                    self.clone()
                        .touch(text(input, "path")?, Action::Replace, source),
                )
                .await;
            }
            "file_rename" => {
                let from = start(target_of(self.roots.clone(), text(input, "old_path")?)).await;
                let to = start(target_of(self.roots.clone(), text(input, "new_path")?)).await;
                let kept = start(self.clone().remove(text(input, "old_path")?)).await;
                let same = match (&from, &to) {
                    (Some(from), Some(to)) => {
                        let first = stat(&from.file).await.and_then(|m| inode(&m, &from.file));
                        let second = stat(&to.file).await.and_then(|m| inode(&m, &to.file));
                        first == second
                    }
                    _ => false,
                };
                if !same {
                    self.touch_in_run(text(input, "new_path")?, Action::Write)
                        .await;
                }
                // The moved content is as recoverable under its new name as it was.
                if kept && let Some(to) = to {
                    self.seen.with(|s| s.owned.push(to));
                }
            }
            "browser_automation" => {
                let action = text(input, "action")?;
                if BROWSER_ACTS.contains(&action.as_str()) {
                    self.ask(
                        FindingKind::Outward,
                        format!("browser {action} acts on a web page"),
                        vec![],
                    );
                }
            }
            _ => self.any_other_tool(tool, input).await?,
        }
        Ok(())
    }

    async fn any_other_tool(self: &Rc<Self>, tool: &str, input: &Value) -> Result<(), JsError> {
        let removes =
            re!(r"(?:^|_)(?:delete|remove|destroy|clear|purge)(?:_|$)", "i").test(tool)?;
        if re!(r"(?:^|_)(?:push|publish|deploy|reset|revert)(?:_|$)", "i").test(tool)? {
            self.ask(
                FindingKind::Outward,
                format!("{tool} may reach outside or rewrite history"),
                vec![],
            );
        }
        let mut named = false;
        for field in PATH_FIELDS {
            let raw = text(input, field)?;
            if raw.is_empty()
                || (field == "target"
                    && !start(names_a_file(self.roots.run.clone(), raw.clone())).await?)
            {
                continue;
            }
            named = true;
            if removes {
                start(self.clone().remove(raw)).await;
            } else {
                self.touch_in_run(raw, Action::Write).await;
            }
        }
        // Write tools whose names say what they touch: no readable target means a new thing.
        let known_writer = re!(
            r"^(?:unity|strada|dotnet)_|^(?:switch_personality|create_personality|create_skill)$",
            ""
        );
        if !named && (removes || !known_writer.test(tool)?) {
            self.ask(
                FindingKind::Unrecognised,
                format!("runs {tool}, and this check cannot read what it changes"),
                vec![],
            );
        }
        Ok(())
    }
}

/// `stat.ino`: the inode, on Windows the file's index.
fn inode(metadata: &fs::Metadata, path: &str) -> Option<u64> {
    sb_log::node_fs::identity(metadata, path)
        .ok()
        .map(|(_, ino)| ino)
}

/// Judge the operations of one write call. `ledger` is read as it is at each step, as the other
/// calls of the task leave it.
///
/// # Errors
///
/// The `RangeError` of a command nested deeper than Node's stack.
pub async fn judge_write(
    operations: Vec<Operation>,
    context: JudgeContext,
    ledger: Owned<Ledger>,
) -> Result<Judged, JsError> {
    let run = start(real_target(resolve(&[&context.root]))).await;
    let source = start(real_target(resolve(&[&context.source_root]))).await;
    let leased = run != source;
    let judge = Rc::new(Judge {
        roots: Roots {
            run,
            source,
            leased,
        },
        own: ledger.with(|l| l.own.iter().cloned().collect()),
        ledger: ledger.clone(),
        seen: Owned::new(Seen::default()),
    });

    for operation in &operations {
        if ADDS_ONLY.contains(&operation.tool.as_str()) {
            continue;
        }
        judge.operation(operation).await?;
    }

    let judged = judge.seen.with(|s| {
        let seen = std::mem::take(s);
        Judged {
            findings: seen.findings,
            changed: seen.changed.items,
            deleted: seen.deleted.items,
            created: seen.created.items,
            owned: seen.owned,
            totals: TrustSize::default(),
        }
    });
    Ok(ledger.with(|l| against_totals(judged, l)))
}

/// The large-change limit of a judged call, against these totals. Calls of one task run side by
/// side and judging reads files, so the gate applies this once more to the ledger as it is when
/// the call is booked.
pub fn against_totals(judged: Judged, ledger: &Ledger) -> Judged {
    let size =
        |before: &[String], now: &[String]| before.iter().chain(now).collect::<HashSet<_>>().len();
    let totals = TrustSize {
        files: size(&ledger.changed, &judged.changed),
        deleted: size(&ledger.deleted, &judged.deleted),
    };
    let windows = ledger.windows.saturating_add(1);
    let large = FindingKind::Trust(TrustKind::LargeChange);
    let mut findings: Vec<Finding> = judged
        .findings
        .into_iter()
        .filter(|finding| finding.kind != large)
        .collect();
    if !judged.changed.is_empty()
        && (totals.files > BULK_CHANGED_FILES.saturating_mul(windows)
            || totals.deleted > BULK_DELETED_FILES.saturating_mul(windows))
    {
        findings.push(Finding {
            kind: large,
            reason: format!(
                "this task has changed {} existing files and deleted {}",
                totals.files, totals.deleted
            ),
            paths: judged.changed.clone(),
        });
    }
    Judged {
        findings,
        totals,
        ..judged
    }
}

/// Hashes what the call left behind, for the files whose content is now the task's own, as an
/// object's entries: in its key order, and `__proto__` is no key of it.
pub async fn owned_content(judged: Judged) -> Vec<(String, String)> {
    let mut own = Object::default();
    for Target { path, file } in judged.owned {
        if let Some(hash) = start(content_hash(file)).await
            && path != "__proto__"
        {
            own.insert(path.as_str(), hash.as_str());
        }
    }
    own.iter()
        .filter_map(|(path, hash)| Some((path.to_string_lossy(), hash.as_str()?.to_string_lossy())))
        .collect()
}

// ─── The verdict ──────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerdictKind {
    Approve,
    Ask,
    Deny,
}

impl VerdictKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub verdict: VerdictKind,
    pub reason: String,
    /// Findings earlier yes answers cover.
    pub by_trust: Vec<Finding>,
    pub asked: Vec<Finding>,
}

fn reasons(list: &[Finding]) -> String {
    let mut set = OrderedSet::default();
    for finding in list {
        set.add(&finding.reason);
    }
    set.items.join("; ")
}

/// `closed` is set once a question of this task got no yes.
pub fn rule_on(
    judged: &Judged,
    closed: Option<&str>,
    ledger: &Ledger,
    streak: impl Fn(TrustKind) -> usize,
) -> Verdict {
    let mut by_trust = Vec::new();
    let mut asked = Vec::new();
    let mut used: HashMap<TrustKind, usize> = ledger.trusted.iter().copied().collect();
    for finding in &judged.findings {
        let FindingKind::Trust(kind) = finding.kind else {
            asked.push(finding.clone());
            continue;
        };
        let yes = streak(kind);
        if yes < TRUST_SMALL_AFTER {
            asked.push(finding.clone());
            continue;
        }
        let sizes = kind.sizes();
        let size = if yes >= TRUST_LARGE_AFTER {
            sizes.large
        } else {
            sizes.small
        };
        let count = used.get(&kind).copied().unwrap_or(0) + finding.paths.len();
        let covered = if kind == TrustKind::LargeChange {
            judged.totals.files <= size.files && judged.totals.deleted <= size.deleted
        } else {
            count <= size.files
        };
        if covered {
            used.insert(kind, count);
            by_trust.push(finding.clone());
        } else {
            asked.push(finding.clone());
        }
    }
    let (verdict, reason) = if asked.is_empty() {
        let reason = if by_trust.is_empty() {
            "can be undone or only adds".to_owned()
        } else {
            format!("covered by earlier yes answers: {}", reasons(&by_trust))
        };
        (VerdictKind::Approve, reason)
    } else if closed.is_some() {
        (
            VerdictKind::Deny,
            format!(
                "an earlier question of this task got no yes; {}",
                reasons(&asked)
            ),
        )
    } else {
        (VerdictKind::Ask, reasons(&asked))
    };
    Verdict {
        verdict,
        reason,
        by_trust,
        asked,
    }
}
