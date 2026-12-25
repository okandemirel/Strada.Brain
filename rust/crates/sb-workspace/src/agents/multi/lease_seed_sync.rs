//! `agents/multi/lease-seed-sync.ts`: the seed of a worktree lease, which is what the project
//! holds that its HEAD does not.

use std::fs;
use std::rc::Rc;

use sb_js::{len16, path, slice16};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::common::path_containment::{NATIVE, is_at_or_inside};
use sb_rt::start;

use super::cp_sync::cp_sync;
use super::git::{clip, params};
use super::lease_commit_list::LEASE_SEED_EMAIL;
use super::workspace_lease_manager::{WorkspaceCommandParams, WorkspaceCommandRunner};
use crate::error::{Error, Result};
use crate::fsx;
use crate::re::{fixed, test};

/// Upper bound on uncommitted paths outside the project's own content that are copied into a
/// workspace.
const MAX_UNCOMMITTED_ENTRIES: usize = 2000;
// Paths the lease must always be seeded with: the project's own content.
fixed!(
    PROJECT_CONTENT_RE,
    r"^(?:\.gitmodules$|style\.json$|Assets[/\\]|Packages[/\\]|ProjectSettings[/\\]|src[/\\])",
    ""
);
/// Ceiling for `git status -z` output.
const GIT_STATUS_MAX_OUTPUT_BYTES: f64 = 32.0 * 1024.0 * 1024.0;

struct PorcelainEntry {
    path: String,
    deleted: bool,
}

/// Parse `git status --porcelain=v1 -uall -z`.
fn parse_porcelain_z(stdout: &str) -> Vec<PorcelainEntry> {
    let fields: Vec<&str> = stdout.split('\0').collect();
    let mut entries = Vec::new();
    let mut i = 0;
    while let Some(field) = fields.get(i) {
        i += 1;
        if field.is_empty() || len16(field) < 4 {
            continue;
        }
        let units: Vec<u16> = field.encode_utf16().take(2).collect();
        let is = |at: usize, letter: char| units.get(at) == Some(&(letter as u16));
        let file = slice16(field, 3, None).into_owned();
        if file.is_empty() {
            continue;
        }
        if is(0, 'R') || is(0, 'C') {
            let original = fields.get(i);
            i += 1;
            if let Some(original) = original.filter(|o| !o.is_empty()) {
                entries.push(PorcelainEntry {
                    path: (*original).to_owned(),
                    deleted: is(0, 'R'),
                });
            }
            entries.push(PorcelainEntry {
                path: file,
                deleted: false,
            });
            continue;
        }
        entries.push(PorcelainEntry {
            path: file,
            deleted: is(0, 'D') || is(1, 'D'),
        });
    }
    entries
}

fn warn<const N: usize>(message: &str, fields: [(&str, MetaValue); N]) -> Result<()> {
    let meta: Meta = fields.into_iter().collect();
    get_logger_safe().warn(message, Some(meta))?;
    Ok(())
}

/// Git on a submodule's checkout in the lease; a lease without that checkout is not handed out.
async fn in_checkout(
    run: WorkspaceCommandRunner,
    cwd: String,
    args: Vec<String>,
    timeout_ms: f64,
) -> Result<()> {
    let mut all = vec!["-C", cwd.as_str()];
    all.extend(args.iter().map(String::as_str));
    let result = run(params(&all, &cwd, timeout_ms)).await?;
    if result.exit_code == 0 {
        return Ok(());
    }
    warn(
        "Could not check a submodule out in the worktree — the workspace is copied instead",
        [("stderr", MetaValue::from(clip(&result.stderr, 200)))],
    )?;
    Err(Error::Message(
        "the lease's submodule checkout failed".to_owned(),
    ))
}

fn words_of(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

/// The repository of `source`, cloned to `target` with no file written and no way back to it.
async fn clone_without_files(
    run: WorkspaceCommandRunner,
    source: String,
    target: String,
    timeout_ms: f64,
) -> Result<()> {
    fsx::remove_tree(&target)?;
    let clone = words_of(&[
        "-c",
        "protocol.file.allow=always",
        "clone",
        "-q",
        "--no-checkout",
        "-c",
        "core.logAllRefUpdates=true",
        &source,
        &target,
    ]);
    start(in_checkout(
        run.clone(),
        path::dirname(&target),
        clone,
        timeout_ms,
    ))
    .await?;
    // A push from the lease would otherwise write into the project's checkout.
    let unlink = words_of(&["remote", "remove", "origin"]);
    start(in_checkout(run, target, unlink, timeout_ms)).await
}

/// Top-level names the lease neither copies nor commits.
pub type LeavesOut = Rc<dyn Fn(&str) -> bool>;

/// What [`sync_uncommitted_state`] is given.
#[derive(Clone)]
pub struct UncommittedSeed {
    pub run: WorkspaceCommandRunner,
    pub project_root: String,
    pub lease_root: String,
    pub workspace_path: String,
    pub timeout_ms: f64,
    pub leaves_out: LeavesOut,
}

fn is_directory(file: &str) -> Result<bool> {
    let found = fs::symlink_metadata(file).map_err(|e| fsx::error(&e, "lstat", file))?;
    Ok(found.is_dir())
}

fn is_file_itself(file: &str) -> Result<bool> {
    let found = fs::symlink_metadata(file).map_err(|e| fsx::error(&e, "lstat", file))?;
    Ok(found.is_file())
}

/// Carry the project's uncommitted state into the fresh worktree, and commit it there as the
/// lease's baseline.
pub async fn sync_uncommitted_state(seed: UncommittedSeed) -> Result<()> {
    let UncommittedSeed {
        run,
        project_root,
        lease_root,
        workspace_path,
        timeout_ms,
        leaves_out,
    } = seed;
    let result = run(WorkspaceCommandParams {
        // This output is data, not a log.
        max_output: Some(GIT_STATUS_MAX_OUTPUT_BYTES),
        ..params(
            &[
                "-C",
                &project_root,
                "status",
                "--porcelain=v1",
                "-uall",
                "-z",
            ],
            &project_root,
            timeout_ms,
        )
    })
    .await?;

    if result.exit_code != 0 {
        return warn(
            "Could not read uncommitted project state for the workspace",
            [
                ("stderr", MetaValue::from(clip(&result.stderr, 300))),
                (
                    "consequence",
                    MetaValue::from("the agent sees the last commit, not the user's working tree"),
                ),
            ],
        );
    }

    // A complete -z listing ends with a NUL.
    if !result.stdout.is_empty() && !result.stdout.ends_with('\0') {
        return warn(
            "Uncommitted project state was truncated; workspace seeded from HEAD only",
            [
                ("bytes", MetaValue::from(len16(&result.stdout) as f64)),
                (
                    "consequence",
                    MetaValue::from("the agent may not see files the user has not committed"),
                ),
            ],
        );
    }

    // The same excludes the seed and commit walks use, before the budget is applied.
    let entries: Vec<PorcelainEntry> = parse_porcelain_z(&result.stdout)
        .into_iter()
        .filter(|entry| {
            let first = entry.path.split(['/', '\\']).next().unwrap_or_default();
            first.is_empty() || !leaves_out(first)
        })
        .collect();
    let total = entries.len();
    let mut content = Vec::new();
    let mut other = Vec::new();
    for entry in entries {
        if test(&PROJECT_CONTENT_RE, &entry.path)? {
            content.push(entry);
        } else {
            other.push(entry);
        }
    }
    let in_full = content.len();
    other.truncate(MAX_UNCOMMITTED_ENTRIES);
    let mut applied = content;
    applied.append(&mut other);
    if total > applied.len() {
        // Never silently truncate.
        warn(
            "Project has more uncommitted paths outside its content than the workspace seeds",
            [
                ("total", MetaValue::from(total as f64)),
                ("seeded", MetaValue::from(applied.len() as f64)),
                ("skipped", MetaValue::from((total - applied.len()) as f64)),
                ("contentSeededInFull", MetaValue::from(in_full as f64)),
            ],
        )?;
    }

    for PorcelainEntry { path: rel, deleted } in &applied {
        // The lease root can sit inside the project.
        let source = path::join(&[&project_root, rel]);
        let target = path::join(&[&workspace_path, rel]);
        if is_at_or_inside(&lease_root, &source, &NATIVE) {
            continue;
        }

        if *deleted || !fsx::exists(&source) {
            fsx::remove_tree(&target)?;
            continue;
        }
        fsx::make_dirs(&path::dirname(&target))?;
        // A nested `.git` file is a submodule's pointer; a git dir travels only where the lease
        // has no checkout of its own.
        let travels = |from: &str| -> Result<bool> {
            Ok(path::basename(from) != ".git"
                || (is_directory(from)?
                    && !fsx::exists(&path::join(&[
                        &workspace_path,
                        &fsx::relative(&project_root, from),
                    ]))))
        };
        // A `.git` file with no checkout under it in the lease: a submodule added but not
        // committed.
        let pointer = path::join(&[&source, ".git"]);
        let unchecked = is_directory(&source)?
            && fsx::exists(&pointer)
            && is_file_itself(&pointer)?
            && !fsx::exists(&path::join(&[&target, ".git"]));
        if unchecked {
            start(clone_without_files(
                run.clone(),
                source.clone(),
                target.clone(),
                timeout_ms,
            ))
            .await?;
        }
        cp_sync(&source, &target, &travels)?;
        // Its index is HEAD's only now.
        if unchecked {
            let reset = words_of(&["reset", "-q"]);
            start(in_checkout(run.clone(), target, reset, timeout_ms)).await?;
        }
    }

    // The synced working state becomes the worktree's baseline commit.
    if !applied.is_empty() {
        let git = |args: &[&str]| {
            let mut all = vec!["-C", workspace_path.as_str()];
            all.extend_from_slice(args);
            run(params(&all, &workspace_path, timeout_ms))
        };
        let mut step = git(&["add", "-A"]).await?;
        if step.exit_code == 0 {
            let email = format!("user.email={LEASE_SEED_EMAIL}");
            // Empty when the only changes are inside a submodule's own checkout.
            step = git(&[
                "-c",
                "user.name=Strada.Brain lease",
                "-c",
                &email,
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--no-verify",
                "--allow-empty",
                "--allow-empty-message",
                "-m",
                "lease seed: the project's uncommitted working state (baseline, never pushed)",
            ])
            .await?;
        }
        if step.exit_code != 0 {
            warn(
                "Could not commit the seeded working state in the worktree — the workspace is copied instead",
                [("stderr", MetaValue::from(clip(&step.stderr, 200)))],
            )?;
            return Err(Error::Message(
                "the lease's baseline commit failed".to_owned(),
            ));
        }
    }
    Ok(())
}
