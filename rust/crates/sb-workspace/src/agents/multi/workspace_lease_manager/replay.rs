//! Replay the agent's lease commits onto the project's HEAD, built through a temporary index so
//! the user's own staged changes are neither committed nor disturbed.

use std::collections::HashSet;
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_js::{JsString, path, trim};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::start;
use sb_security::security::framework_package_path::is_framework_package_path;
use sb_values::agents::multi::workspace_lease_sidecar_files::LEASE_SIDECAR_FILES;

use super::super::git::{clip, params};
use super::super::lease_commit_list::{
    LEASE_SEED_EMAIL, LeaseCommit, LeaseDiffEntry, OnUnreadable, hash_lease_paths,
    lease_holds_only_its_own, list_lease_commits, read_commit_diffs,
};
use super::super::lease_copy_excludes::process_env;
use super::super::lease_seed_sidecar::as_record;
use super::super::lease_submodule_replay::replay_submodule_commits;
use super::super::system_owned_path::is_system_owned_check_path;
use super::super::workspace_change_review::ReviewedHistory;
use super::super::workspace_commit_result::{CommitsReplayed, SubmoduleReplay};
use super::WorkspaceCommandParams;
use super::manager::{Inner, os_tmpdir, random_uuid};
use crate::error::Result;
use crate::fsx;

type Replayed = Option<(CommitsReplayed, Option<ReviewedHistory>)>;

type Env = Vec<(String, Option<String>)>;

/// A path as git writes it, spelled as this platform does.
fn to_native(posix: &str) -> String {
    posix.replace('/', &path::SEP.to_string())
}

/// `{ ...env, KEY: value }`.
fn with_var(mut env: Env, key: &str, value: &str) -> Env {
    match env.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = Some(value.to_owned()),
        None => env.push((key.to_owned(), Some(value.to_owned()))),
    }
    env
}

fn log<const N: usize>(warn: bool, message: &str, fields: [(&str, MetaValue); N]) -> Result<()> {
    let meta: Meta = fields.into_iter().collect();
    match warn {
        true => get_logger_safe().warn(message, Some(meta))?,
        false => get_logger_safe().info(message, Some(meta))?,
    }
    Ok(())
}

fn first_ten(items: &LinkedHashSet<String>) -> MetaValue {
    MetaValue::from(items.iter().take(10).cloned().collect::<Vec<_>>())
}

fn report(
    replayed: usize,
    skipped: usize,
    shas: Vec<String>,
    submodules: Vec<SubmoduleReplay>,
) -> CommitsReplayed {
    CommitsReplayed {
        replayed: replayed as f64,
        skipped: skipped as f64,
        shas,
        submodules: (!submodules.is_empty()).then_some(submodules),
    }
}

/// The first line of a commit's message.
fn subject(commit: &LeaseCommit) -> &str {
    commit.message.split('\n').next().unwrap_or_default()
}

/// Git at the source root.
struct Git {
    inner: Rc<Inner>,
    source_root: String,
}

impl Git {
    async fn run(&self, args: &[&str], env: Option<&Env>) -> Result<super::WorkspaceCommandResult> {
        let mut all = vec!["-C", self.source_root.as_str()];
        all.extend_from_slice(args);
        let asked = WorkspaceCommandParams {
            env: env.cloned(),
            ..params(&all, &self.source_root, self.inner.worktree_timeout_ms)
        };
        Ok((self.inner.command_runner)(asked).await?)
    }
}

pub(super) async fn replay_lease_commits(
    inner: Rc<Inner>,
    source_root: String,
    workspace_path: String,
    held_rels: LinkedHashSet<String>,
    deleted_rels: LinkedHashSet<String>,
) -> Result<Replayed> {
    let dot_git = fsx::io(std::fs::metadata(path::join(&[&workspace_path, ".git"]))).await;
    // A worktree's `.git` is a file; a temp copy has none, a repository has a folder.
    if !dot_git.is_ok_and(|found| found.is_file()) {
        return Ok(None);
    }
    let held_prefixes: Vec<String> = held_rels
        .iter()
        .map(|h| format!("{h}{}", path::SEP))
        .collect();
    let is_held = |rel: &str| {
        held_rels.contains(rel) || held_prefixes.iter().any(|p| rel.starts_with(p.as_str()))
    };
    // A lease of a lease has no branch to land on.
    if fsx::resolve(&[&source_root]) != fsx::resolve(&[&inner.project_root]) {
        return Ok(None);
    }
    inner
        .unreadable_lease_commits
        .borrow_mut()
        .remove(&workspace_path);
    let baseline = inner
        .lease_baselines
        .borrow()
        .get(&workspace_path)
        .cloned()
        .flatten();
    let on_unreadable: OnUnreadable = {
        let (inner, workspace_path) = (inner.clone(), workspace_path.clone());
        Rc::new(move || {
            inner
                .unreadable_lease_commits
                .borrow_mut()
                .insert(workspace_path.clone());
        })
    };
    let commits = start(list_lease_commits(
        inner.command_runner.clone(),
        workspace_path.clone(),
        inner.worktree_timeout_ms,
        baseline.as_ref().map(|b| b.commit.clone()),
        Some(on_unreadable),
    ))
    .await?;
    let commit_list_complete = !inner
        .unreadable_lease_commits
        .borrow()
        .contains(&workspace_path);
    let baselines = baseline.as_ref().and_then(|b| as_record(&b.submodules));
    let replayable = match &baseline {
        Some(baseline) if !commits.is_empty() => {
            start(lease_holds_only_its_own(
                inner.command_runner.clone(),
                source_root.clone(),
                workspace_path.clone(),
                baseline.commit.clone(),
                inner.worktree_timeout_ms,
            ))
            .await?
        }
        _ => false,
    };
    let submodule_commits = || {
        start(replay_submodule_commits(
            inner.command_runner.clone(),
            source_root.clone(),
            workspace_path.clone(),
            inner.worktree_timeout_ms,
            baselines.clone(),
        ))
    };
    if !replayable {
        if !commits.is_empty() {
            log(
                true,
                "Lease commits NOT replayed — where they start is unknown, or some were not made in the lease; kept on a salvage branch",
                [
                    ("workspacePath", MetaValue::from(workspace_path.as_str())),
                    ("commits", MetaValue::from(commits.len() as f64)),
                ],
            )?;
        }
        // The agent may have committed inside a submodule.
        let submodules = submodule_commits().await?;
        return Ok((!submodules.is_empty() || !commits.is_empty())
            .then(|| (report(0, commits.len(), Vec::new(), submodules), None)));
    }

    let git = Git {
        inner: inner.clone(),
        source_root: source_root.clone(),
    };
    let mut replayed_shas: LinkedHashSet<String> = LinkedHashSet::new();
    let mut project_shas = Vec::new();
    let mut touched: LinkedHashSet<String> = LinkedHashSet::new();
    let tmp_index = path::join(&[
        &os_tmpdir(&process_env),
        &format!("strada-lease-replay-{}.index", random_uuid()?),
    ]);
    let env = with_var(process_vars(), "GIT_INDEX_FILE", &tmp_index);
    let per_commit = start(read_commit_diffs(
        inner.command_runner.clone(),
        workspace_path.clone(),
        commits.clone(),
        inner.worktree_timeout_ms,
    ))
    .await?;
    let entries_of = |sha: &str| per_commit.get(sha).and_then(Option::as_ref);

    // The content the lease actually holds, decided for the whole series before anything moves.
    let mut last_touch: LinkedHashMap<&str, &LeaseDiffEntry> = LinkedHashMap::new();
    for commit in &commits {
        for entry in entries_of(&commit.sha).into_iter().flatten() {
            match last_touch.get_mut(entry.path.as_str()) {
                Some(slot) => *slot = entry,
                None => {
                    last_touch.insert(&entry.path, entry);
                }
            }
        }
    }
    let mut withdrawn: LinkedHashSet<String> = LinkedHashSet::new();
    let mut to_hash = Vec::new();
    for (file, entry) in &last_touch {
        if entry.submodule {
            continue; // submodule pointers are not files
        }
        if entry.status == "D" {
            // The series ends by deleting it. A deletion that did not travel home holds every
            // earlier version back.
            if !deleted_rels.contains(&to_native(file)) {
                withdrawn.insert((*file).to_owned());
            }
            continue;
        }
        to_hash.push((*file).to_owned());
    }
    let current_shas = start(hash_lease_paths(
        inner.command_runner.clone(),
        workspace_path.clone(),
        to_hash.clone(),
        inner.worktree_timeout_ms,
    ))
    .await?;
    for file in &to_hash {
        let now = current_shas.get(file).and_then(Option::as_ref);
        if now.is_none() || now != last_touch.get(file.as_str()).map(|e| &e.sha) {
            withdrawn.insert(file.clone());
        }
    }
    if !withdrawn.is_empty() {
        log(
            false,
            "Lease replay held paths the worker changed after committing them",
            [
                ("held", MetaValue::from(withdrawn.len() as f64)),
                ("paths", first_ten(&withdrawn)),
            ],
        )?;
    }
    // The chain is built before the branch moves.
    let start_head = git.run(&["rev-parse", "--verify", "HEAD"], None).await?;
    if start_head.exit_code != 0 {
        return Ok(None); // an unborn branch has nothing to build on
    }
    let base_sha = trim(&start_head.stdout).to_owned();
    let mut head_sha = base_sha.clone();
    // A commit the enumeration could not read is a hole in the series.
    let mut failed_mid_series = !commit_list_complete;
    let built: Result<()> = async {
        for commit in &commits {
            // A commit whose diff could not be read is not an empty commit.
            let Some(entries) = entries_of(&commit.sha) else {
                failed_mid_series = true;
                continue;
            };
            let mut adds: Vec<&LeaseDiffEntry> = Vec::new();
            let mut removes: Vec<&str> = Vec::new();
            for entry in entries {
                let posix_path = entry.path.as_str();
                if entry.submodule || withdrawn.contains(posix_path) {
                    continue;
                }
                // The lease's own bookkeeping, never project content.
                if !posix_path.contains('/') && LEASE_SIDECAR_FILES.contains(&posix_path) {
                    continue;
                }
                let native = to_native(posix_path);
                let rel = native.as_str();
                if is_held(rel) {
                    continue;
                }
                // No lease commit carries a check or a framework package edit into the
                // project's history.
                if is_system_owned_check_path(rel, None) || is_framework_package_path(rel)? {
                    continue;
                }
                if !inner
                    .should_commit_entry(&workspace_path, &path::join(&[&workspace_path, rel]))?
                {
                    continue;
                }
                if entry.status == "D" {
                    if deleted_rels.contains(rel) {
                        removes.push(posix_path);
                    }
                    continue;
                }
                adds.push(entry);
            }
            if adds.is_empty() && removes.is_empty() {
                continue;
            }
            fsx::remove_file(&tmp_index)?;
            let read = git.run(&["read-tree", &head_sha], Some(&env)).await?;
            if read.exit_code != 0 {
                failed_mid_series = true;
                continue;
            }
            let mut staged = true;
            for chunk in adds.chunks(200) {
                if !staged {
                    break;
                }
                let infos: Vec<String> = chunk
                    .iter()
                    .map(|a| format!("{},{},{}", a.mode, a.sha, a.path))
                    .collect();
                let mut args = vec!["update-index", "--add"];
                for info in &infos {
                    args.extend(["--cacheinfo", info]);
                }
                staged = git.run(&args, Some(&env)).await?.exit_code == 0;
            }
            for chunk in removes.chunks(200) {
                if !staged {
                    break;
                }
                let mut args = vec!["update-index", "--force-remove", "--"];
                args.extend_from_slice(chunk);
                staged = git.run(&args, Some(&env)).await?.exit_code == 0;
            }
            if !staged {
                failed_mid_series = true;
                continue;
            }
            let tree = git.run(&["write-tree"], Some(&env)).await?;
            let head_tree = git
                .run(&["rev-parse", &format!("{head_sha}^{{tree}}")], None)
                .await?;
            // A tree that could not be written or read is a failed inspection.
            if tree.exit_code != 0 || head_tree.exit_code != 0 {
                failed_mid_series = true;
                continue;
            }
            if trim(&tree.stdout) == trim(&head_tree.stdout) {
                continue;
            }
            let author_name = Some(commit.author_name.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or("Strada.Brain lease");
            let author_email = Some(commit.author_email.as_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(LEASE_SEED_EMAIL);
            let message = format!(
                "{}\n\nStrada-Lease: {}\nStrada-Lease-Commit: {}",
                commit.message,
                path::basename(&workspace_path),
                commit.sha
            );
            let authored = with_var(env.clone(), "GIT_AUTHOR_NAME", author_name);
            let authored = with_var(authored, "GIT_AUTHOR_EMAIL", author_email);
            let made = git
                .run(
                    &[
                        "-c",
                        &format!("user.name={author_name}"),
                        "-c",
                        &format!("user.email={author_email}"),
                        "commit-tree",
                        trim(&tree.stdout),
                        "-p",
                        &head_sha,
                        "-m",
                        &message,
                    ],
                    Some(&authored),
                )
                .await?;
            if made.exit_code != 0 {
                log(
                    true,
                    "Could not replay a lease commit into the project",
                    [
                        ("sha", MetaValue::from(commit.sha.as_str())),
                        ("stderr", MetaValue::from(clip(&made.stderr, 200))),
                    ],
                )?;
                failed_mid_series = true;
                break; // later commits build on this one
            }
            head_sha = trim(&made.stdout).to_owned();
            replayed_shas.insert(commit.sha.clone());
            project_shas.push(head_sha.clone());
            for added in &adds {
                if !touched.contains(&added.path) {
                    touched.insert(added.path.clone());
                }
            }
            for removed in &removes {
                if !touched.contains(*removed) {
                    touched.insert((*removed).to_owned());
                }
            }
        }
        // One move, at the end.
        if failed_mid_series && head_sha != base_sha {
            log(
                true,
                "Lease replay could not build the whole series — the project's branch was left where it was",
                [
                    ("built", MetaValue::from(replayed_shas.len() as f64)),
                    ("of", MetaValue::from(commits.len() as f64)),
                ],
            )?;
            replayed_shas.clear();
            project_shas.clear();
            touched.clear();
        } else if head_sha != base_sha {
            let reflog = format!(
                "strada lease replay: {}",
                commits.first().map_or("", subject)
            );
            let moved = git
                .run(
                    &["update-ref", "-m", &reflog, "HEAD", &head_sha, &base_sha],
                    None,
                )
                .await?;
            if moved.exit_code != 0 {
                log(
                    true,
                    "Project HEAD moved during lease commit replay — nothing was applied",
                    [("stderr", MetaValue::from(clip(&moved.stderr, 200)))],
                )?;
                replayed_shas.clear();
                project_shas.clear();
                touched.clear();
            }
        }
        if !touched.is_empty() {
            refresh_index(&git, &base_sha, &touched).await?;
        }
        Ok(())
    }
    .await;
    fsx::remove_file(&tmp_index)?;
    built?;
    // Includes commits left after a stopped replay.
    let skipped = commits.len() - replayed_shas.len();
    inner.replayed_lease_commits.borrow_mut().insert(
        workspace_path.clone(),
        replayed_shas.iter().cloned().collect::<HashSet<_>>(),
    );
    if !replayed_shas.is_empty() || skipped > 0 {
        let subjects: Vec<JsString> = commits
            .iter()
            .filter(|c| replayed_shas.contains(&c.sha))
            .map(|c| JsString::from(subject(c)).slice(0, Some(80)))
            .take(5)
            .collect();
        log(
            false,
            "Lease commits replayed into the project",
            [
                ("replayed", MetaValue::from(replayed_shas.len() as f64)),
                ("skipped", MetaValue::from(skipped as f64)),
                ("subjects", MetaValue::from(subjects)),
            ],
        )?;
    }
    let submodules = submodule_commits().await?;
    // `projectShas` is emptied on every path that left the branch where it was.
    let history = (!project_shas.is_empty()).then(|| ReviewedHistory {
        base: base_sha,
        head: head_sha,
        commits: project_shas.clone(),
        paths: touched.iter().cloned().collect(),
        raw: None,
    });
    Ok(Some((
        report(replayed_shas.len(), skipped, project_shas, submodules),
        history,
    )))
}

/// Point the real index at HEAD for exactly the replayed paths, except where the person had
/// staged something of their own on one of them.
async fn refresh_index(git: &Git, base_sha: &str, touched: &LinkedHashSet<String>) -> Result<()> {
    let mut staged: LinkedHashSet<String> = LinkedHashSet::new();
    let all: Vec<&str> = touched.iter().map(String::as_str).collect();
    for chunk in all.chunks(200) {
        let mut args = vec!["diff", "--cached", "--name-only", "-z", base_sha, "--"];
        args.extend_from_slice(chunk);
        let diff = git.run(&args, None).await?;
        // An unreadable index means do not touch it.
        let listed: Vec<&str> = if diff.exit_code != 0 {
            chunk.to_vec()
        } else {
            diff.stdout.split('\0').filter(|p| !p.is_empty()).collect()
        };
        for file in listed {
            if !staged.contains(file) {
                staged.insert(file.to_owned());
            }
        }
    }
    if !staged.is_empty() {
        log(
            false,
            "Lease replay left the index alone where someone had staged their own version",
            [("paths", first_ten(&staged))],
        )?;
    }
    let paths: Vec<&str> = all.into_iter().filter(|p| !staged.contains(*p)).collect();
    for chunk in paths.chunks(200) {
        let mut args = vec!["reset", "-q", "HEAD", "--"];
        args.extend_from_slice(chunk);
        git.run(&args, None).await?;
    }
    Ok(())
}

/// `process.env`.
fn process_vars() -> Env {
    sb_log::runtime_paths::env_vars()
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                Some(v.to_string_lossy().into_owned()),
            )
        })
        .collect()
}
