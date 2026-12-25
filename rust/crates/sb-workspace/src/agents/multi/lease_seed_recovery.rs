//! `agents/multi/lease-seed-recovery.ts`: the seed a salvage judges a crashed lease by, when the
//! previous version wrote it and named no revision that can be trusted.

use std::fs;
use std::io;
use std::rc::Rc;

use sb_js::{path, trim};
use sb_rt::start;

use super::git::params;
use super::lease_commit_list::LEASE_SEED_EMAIL;
use super::lease_head_log::read_head_log;
use super::lease_seed_revision::{UNVOUCHED, seed_head_verdict};
use super::lease_seed_sidecar::{PersistedLeaseSeed, SeedMap, set_stamp};
use super::lease_submodule_replay::list_submodule_paths;
use super::workspace_lease_manager::{WorkspaceCommandParams, WorkspaceCommandRunner};
use crate::error::Result;
use crate::fsx;

/// A worktree lease still says what it was given: its checkout, or the seed commit on top of it.
/// A seeded file is judged by content against that. A temp copy's stamps already answer.
pub async fn recover_seed(
    run: WorkspaceCommandRunner,
    project_root: String,
    workspace_path: String,
    seed: Option<PersistedLeaseSeed>,
    timeout_ms: f64,
) -> Result<Option<PersistedLeaseSeed>> {
    let Some(seed) = seed else { return Ok(None) };
    if !seed.revision_unrecorded || !is_git_file(&path::join(&[&workspace_path, ".git"]))? {
        return Ok(Some(seed));
    }
    let moves = start(read_head_log(
        run.clone(),
        workspace_path.clone(),
        timeout_ms,
    ))
    .await?;
    // Without the entry `git worktree add` wrote, the log does not reach back to what was given.
    let given = moves
        .last()
        .filter(|checkout| checkout.subject.is_empty())
        .map(|checkout| {
            moves
                .iter()
                .rev()
                .find(|m| {
                    m.author_email == LEASE_SEED_EMAIL
                        && m.subject.starts_with("commit: lease seed:")
                })
                .map_or(&checkout.sha, |m| &m.sha)
                .clone()
        });
    let lease_seed = Rc::new(seed.lease_seed);
    let held = match given.as_deref().filter(|given| !given.is_empty()) {
        Some(given) => {
            start(paths_the_project_changed(
                run,
                project_root,
                workspace_path,
                given.to_owned(),
                lease_seed.clone(),
                timeout_ms,
            ))
            .await?
        }
        None => lease_seed.keys().cloned().collect(),
    };
    let mut source_seed = seed.source_seed;
    for rel in held {
        set_stamp(&mut source_seed, &rel, UNVOUCHED);
    }
    Ok(Some(PersistedLeaseSeed {
        seed_head: given,
        lease_seed: Rc::unwrap_or_clone(lease_seed),
        source_seed,
        baseline: seed.baseline,
        revision_unrecorded: seed.revision_unrecorded,
    }))
}

/// `statSync(file, { throwIfNoEntry: false })?.isFile()`.
fn is_git_file(file: &str) -> Result<bool> {
    match fs::metadata(file) {
        Ok(found) => Ok(found.is_file()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(fsx::error(&e, "stat", file).into()),
    }
}

/// The seeded paths where the project no longer holds what `given` does, submodules included.
async fn paths_the_project_changed(
    run: WorkspaceCommandRunner,
    project_root: String,
    workspace_path: String,
    given: String,
    lease_seed: Rc<SeedMap>,
    timeout_ms: f64,
) -> Result<Vec<String>> {
    let git = |cwd: &str, args: &[&str]| {
        let mut all = vec!["-C", cwd];
        all.extend_from_slice(args);
        run(WorkspaceCommandParams {
            max_output: Some(64.0 * 1024.0 * 1024.0),
            ..params(&all, cwd, timeout_ms)
        })
    };
    let mut checkouts = vec![(String::new(), given.clone())];
    let subs = start(list_submodule_paths(
        run.clone(),
        workspace_path.clone(),
        timeout_ms,
    ))
    .await?;
    for sub_path in subs {
        let spec = format!("{given}:{sub_path}");
        let pointer = git(
            &workspace_path,
            &["rev-parse", "--verify", "--quiet", &spec],
        )
        .await?;
        checkouts.push((sub_path, trim(&pointer.stdout).to_owned()));
    }
    let mut held = Vec::new();
    for (prefix, revision) in checkouts {
        let root = path::join(&[&project_root, &prefix]);
        let diff = git(
            &root,
            &["diff", "--name-only", "--no-renames", "-z", &revision, "--"],
        )
        .await?;
        if diff.exit_code != 0 {
            let under = path::join(&[&prefix, "/"]);
            held.extend(
                lease_seed
                    .keys()
                    .filter(|rel| prefix.is_empty() || rel.starts_with(&under))
                    .cloned(),
            );
            continue;
        }
        for file in diff.stdout.split('\0').filter(|file| !file.is_empty()) {
            let rel = path::join(&[&prefix, file]);
            // The diff also names a file git does not track there, so each one is confirmed by
            // its bytes.
            if lease_seed.contains_key(&rel) {
                let verdict = start(seed_head_verdict(
                    run.clone(),
                    root.clone(),
                    Some(revision.clone()),
                    file.to_owned(),
                    path::join(&[&project_root, &rel]),
                ))
                .await;
                if verdict.as_str() != "same" {
                    held.push(rel);
                }
            }
        }
    }
    Ok(held)
}
