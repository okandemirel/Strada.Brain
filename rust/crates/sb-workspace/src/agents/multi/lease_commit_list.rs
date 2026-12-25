//! `agents/multi/lease-commit-list.ts`: the commits a git-worktree lease holds, and the salvage
//! branch that keeps those the project did not receive.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::json::{Object, Value};
use sb_js::{path, trim};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::start;

use super::git::{clip, params, words};
pub use super::lease_head_log::{lease_holds_only_its_own, reflog_on_env};
use super::lease_seed_revision::read_head;
use super::lease_seed_sidecar::LeaseBaseline;
use super::lease_submodule_replay::list_submodule_paths;
use super::workspace_lease_manager::{WorkspaceCommandParams, WorkspaceCommandRunner};
use crate::error::Result;
use crate::fsx;
use crate::re::{fixed, test};

/// Author of the lease's seed commit; the one commit in a lease that is never the agent's.
pub const LEASE_SEED_EMAIL: &str = "lease@strada.local";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseCommit {
    pub sha: String,
    pub author_name: String,
    pub author_email: String,
    pub message: String,
}

/// Where the worker's commits start: the lease's HEAD once seeding is over, seed commit
/// included, and that of each submodule it checked out.
pub async fn read_lease_baseline(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    timeout_ms: f64,
) -> Result<Option<LeaseBaseline>> {
    let Some(commit) = start(read_head(run.clone(), workspace_path.clone())).await else {
        return Ok(None);
    };
    let mut submodules = Object::new();
    let paths = start(list_submodule_paths(
        run.clone(),
        workspace_path.clone(),
        timeout_ms,
    ))
    .await?;
    for sub_path in paths {
        let root = path::join(&[&workspace_path, &sub_path]);
        if let Some(head) = start(read_head(run.clone(), root)).await {
            submodules.insert(sub_path, head);
        }
    }
    Ok(Some(LeaseBaseline {
        commit,
        submodules: Value::Object(submodules),
    }))
}

/// Called for each commit that could not be read.
pub type OnUnreadable = Rc<dyn Fn()>;

/// The lease's own commits since `baseline`, oldest first. The seed commit is left out.
pub async fn list_lease_commits(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    timeout_ms: f64,
    baseline: Option<String>,
    on_unreadable: Option<OnUnreadable>,
) -> Result<Vec<LeaseCommit>> {
    let git = |args: &[&str]| {
        let mut all = vec!["-C", workspace_path.as_str()];
        all.extend_from_slice(args);
        run(params(&all, &workspace_path, timeout_ms))
    };
    let mut args = vec!["rev-list", "--reverse", "HEAD", "--not"];
    if let Some(baseline) = baseline.as_deref().filter(|b| !b.is_empty()) {
        args.push(baseline);
    }
    args.extend(["--branches", "--tags", "--remotes"]);
    let list = git(&args).await?;
    if list.exit_code != 0 {
        return Ok(Vec::new());
    }
    let mut commits = Vec::new();
    for sha in words(&list.stdout) {
        let show = git(&["show", "-s", "--format=%an%x00%ae%x00%B", sha]).await?;
        if show.exit_code != 0 {
            if let Some(on_unreadable) = &on_unreadable {
                on_unreadable();
            }
            continue;
        }
        let mut fields = show.stdout.splitn(3, '\0');
        let author_name = fields.next().unwrap_or("");
        let author_email = fields.next().unwrap_or("");
        if author_email == LEASE_SEED_EMAIL {
            continue;
        }
        commits.push(LeaseCommit {
            sha: sha.to_owned(),
            author_name: author_name.to_owned(),
            author_email: author_email.to_owned(),
            message: trim(fields.next().unwrap_or("")).to_owned(),
        });
    }
    Ok(commits)
}

/// Keep commits the agent made inside the worktree reachable, on a branch of the source
/// repository. Never fails; false means commits the project did not receive could not be put on
/// the branch.
pub async fn preserve_lease_commits(
    run: WorkspaceCommandRunner,
    project_root: String,
    workspace_path: String,
    timeout_ms: f64,
    baseline: Option<String>,
    replayed: HashSet<String>,
) -> bool {
    let preserved = async {
        // A temp copy has no commits of its own, and git run in it may answer for a repository
        // around it.
        let dot_git = path::join(&[&workspace_path, ".git"]);
        match fs::metadata(&dot_git) {
            Ok(stat) if stat.is_file() => {}
            Ok(_) => return Ok(true),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(true);
            }
            Err(e) => return Err(fsx::error(&e, "stat", &dot_git).into()),
        }
        let commits = start(list_lease_commits(
            run.clone(),
            workspace_path.clone(),
            timeout_ms,
            baseline,
            None,
        ))
        .await?;
        let stranded: Vec<&LeaseCommit> = commits
            .iter()
            .filter(|c| !replayed.contains(&c.sha))
            .collect();
        let Some(last) = stranded.last() else {
            return Ok(true);
        };
        let branch = format!("lease-salvage/{}", path::basename(&workspace_path));
        let result = run(params(
            &["-C", &project_root, "branch", "--force", &branch, &last.sha],
            &project_root,
            timeout_ms,
        ))
        .await?;
        let count = stranded.len() as f64;
        if result.exit_code == 0 {
            log(
                false,
                "Preserved lease commits on a salvage branch",
                [
                    ("branch", MetaValue::from(branch)),
                    ("commits", MetaValue::from(count)),
                    (
                        "replayedIntoProject",
                        MetaValue::from(replayed.len() as f64),
                    ),
                ],
            )?;
            return Ok(true);
        }
        log(
            true,
            "Could not put lease commits on a salvage branch",
            [
                ("branch", MetaValue::from(branch)),
                ("commits", MetaValue::from(count)),
                ("stderr", MetaValue::from(clip(&result.stderr, 200))),
            ],
        )?;
        Ok(false)
    };
    let outcome: Result<bool> = preserved.await;
    outcome.unwrap_or_else(|error| {
        let _ = log(
            true,
            "Could not preserve lease commits",
            [
                ("workspacePath", MetaValue::from(workspace_path.as_str())),
                ("error", MetaValue::from(error.to_string())),
            ],
        );
        false
    })
}

fn log<const N: usize>(warn: bool, message: &str, fields: [(&str, MetaValue); N]) -> Result<()> {
    let meta: Meta = fields.into_iter().collect();
    let logger = get_logger_safe();
    match warn {
        true => logger.warn(message, Some(meta))?,
        false => logger.info(message, Some(meta))?,
    }
    Ok(())
}

/// The lease's current sha for each path; nothing where it could not be read.
pub async fn hash_lease_paths(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    paths: Vec<String>,
    timeout_ms: f64,
) -> Result<LinkedHashMap<String, Option<String>>> {
    let out = Rc::new(std::cell::RefCell::new(LinkedHashMap::new()));
    for chunk in paths.chunks(100) {
        start(resolve_chunk(
            run.clone(),
            workspace_path.clone(),
            chunk.to_vec(),
            timeout_ms,
            out.clone(),
        ))
        .await?;
    }
    Ok(out.take())
}

type Hashes = Rc<std::cell::RefCell<LinkedHashMap<String, Option<String>>>>;

fn set_hash(out: &Hashes, file: &str, sha: Option<String>) {
    let mut out = out.borrow_mut();
    match out.get_mut(file) {
        Some(slot) => *slot = sha,
        None => {
            out.insert(file.to_owned(), sha);
        }
    }
}

async fn hash_chunk(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    chunk: Vec<String>,
    timeout_ms: f64,
    out: Hashes,
) -> Result<bool> {
    let mut args = vec!["-C", workspace_path.as_str(), "hash-object", "--"];
    args.extend(chunk.iter().map(String::as_str));
    let hashed = run(WorkspaceCommandParams {
        max_output: Some(4.0 * 1024.0 * 1024.0),
        ..params(&args, &workspace_path, timeout_ms)
    })
    .await?;
    if hashed.exit_code != 0 {
        return Ok(false);
    }
    let shas: Vec<&str> = trim(&hashed.stdout).split('\n').map(trim).collect();
    if shas.len() != chunk.len() {
        return Ok(false);
    }
    for (file, sha) in chunk.iter().zip(shas) {
        set_hash(
            &out,
            file,
            (sb_js::len16(sha) == 40).then(|| sha.to_owned()),
        );
    }
    Ok(true)
}

/// One unreadable path fails its whole batch, so a failed batch is halved until the bad paths
/// are alone.
fn resolve_chunk(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    chunk: Vec<String>,
    timeout_ms: f64,
    out: Hashes,
) -> std::pin::Pin<Box<dyn Future<Output = Result<()>>>> {
    Box::pin(async move {
        if chunk.is_empty()
            || start(hash_chunk(
                run.clone(),
                workspace_path.clone(),
                chunk.clone(),
                timeout_ms,
                out.clone(),
            ))
            .await?
        {
            return Ok(());
        }
        if let [only] = chunk.as_slice() {
            set_hash(&out, only, None);
            return Ok(());
        }
        let (first, second) = chunk.split_at(chunk.len() / 2);
        for half in [first, second] {
            start(resolve_chunk(
                run.clone(),
                workspace_path.clone(),
                half.to_vec(),
                timeout_ms,
                out.clone(),
            ))
            .await?;
        }
        Ok(())
    })
}

/// One path a lease commit changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseDiffEntry {
    pub mode: String,
    pub sha: String,
    pub path: String,
    pub status: String,
    /// A gitlink on either side: a pointer, not one of the agent's files.
    pub submodule: bool,
}

fixed!(
    RAW_DIFF,
    r"^:(\d{6}) (\d{6}) [0-9a-f]+ ([0-9a-f]+) ([A-Z])",
    ""
);

/// What each lease commit changed, read once for the whole series; nothing for one that could
/// not be read.
pub async fn read_commit_diffs(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    commits: Vec<LeaseCommit>,
    timeout_ms: f64,
) -> Result<LinkedHashMap<String, Option<Vec<LeaseDiffEntry>>>> {
    let mut per_commit: LinkedHashMap<String, Option<Vec<LeaseDiffEntry>>> = LinkedHashMap::new();
    let mut set = |sha: &str, entries: Option<Vec<LeaseDiffEntry>>| match per_commit.get_mut(sha) {
        Some(slot) => *slot = entries,
        None => {
            per_commit.insert(sha.to_owned(), entries);
        }
    };
    for commit in &commits {
        let raw = run(WorkspaceCommandParams {
            max_output: Some(64.0 * 1024.0 * 1024.0),
            ..params(
                &[
                    "-C",
                    &workspace_path,
                    "diff-tree",
                    "--no-commit-id",
                    "--no-renames",
                    "--root",
                    "-r",
                    "-z",
                    "--raw",
                    &commit.sha,
                ],
                &workspace_path,
                timeout_ms,
            )
        })
        .await?;
        if raw.exit_code != 0 {
            set(&commit.sha, None);
            continue;
        }
        let fields: Vec<&str> = raw.stdout.split('\0').collect();
        let mut entries = Vec::new();
        for [head, file] in fields.as_chunks::<2>().0 {
            let Some(found) = raw_diff(head)? else {
                continue;
            };
            if file.is_empty() {
                continue;
            }
            let [before, mode, sha, status] = found;
            entries.push(LeaseDiffEntry {
                submodule: before == "160000" || mode == "160000",
                mode,
                sha,
                status,
                path: (*file).to_owned(),
            });
        }
        set(&commit.sha, Some(entries));
    }
    Ok(per_commit)
}

/// The four groups of one `--raw` line.
fn raw_diff(line: &str) -> Result<Option<[String; 4]>> {
    // Only a line that matches is taken apart.
    if !test(&RAW_DIFF, line)? {
        return Ok(None);
    }
    let units: Vec<u16> = line.encode_utf16().collect();
    let found = RAW_DIFF.clone().try_exec(&units)?;
    Ok(found.map(|m| {
        std::array::from_fn(|i| {
            m.group(&units, i + 1)
                .map(String::from_utf16_lossy)
                .unwrap_or_default()
        })
    }))
}
