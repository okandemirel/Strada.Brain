//! `agents/multi/lease-seed-revision.ts`: the revision a lease's content is judged against.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_js::{path, trim};
use sb_rt::{start, try_all};

use super::git::params;
use super::lease_seed_sidecar::{SeedMap, SeedStamp, set_stamp};
use super::workspace_lease_manager::{WorkspaceCommandParams, WorkspaceCommandRunner};
use crate::error::Result;
use crate::fsx;

/// An object id of `len` lowercase hex digits.
fn is_object_id(text: &str, len: std::ops::RangeInclusive<usize>) -> bool {
    len.contains(&sb_js::len16(text))
        && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The checkout's HEAD commit, or nothing when it is not a git checkout.
pub async fn read_head(run: WorkspaceCommandRunner, root: String) -> Option<String> {
    // Only a git checkout has a HEAD; a plain directory consults git for nothing.
    if !fsx::exists(&path::join(&[&root, ".git"])) {
        return None;
    }
    let found = run(params(&["-C", &root, "rev-parse", "HEAD"], &root, 15_000.0))
        .await
        .ok()?;
    let sha = trim(&found.stdout);
    (found.exit_code == 0 && is_object_id(sha, 40..=40)).then(|| sha.to_owned())
}

/// A stamp no file matches: the commit has to look at the content.
pub const UNVOUCHED: SeedStamp = SeedStamp {
    m: -1.0,
    s: -1.0,
    c: f64::NAN,
    absent: false,
    h: None,
};

/// The lease [`seeded_revision`] settles.
#[derive(Clone)]
pub struct SeededLease {
    pub source_root: String,
    pub workspace_path: String,
    pub worktree: bool,
    pub taken_from: Option<String>,
    pub lease_seed: Rc<SeedMap>,
    pub source_seed: Rc<RefCell<SeedMap>>,
}

/// The revision the lease was really seeded from, settled once seeding is over.
pub async fn seeded_revision(
    run: WorkspaceCommandRunner,
    lease: SeededLease,
) -> Result<Option<String>> {
    // Nothing: the source is not a git checkout, and no revision answers for it.
    let head_after_seed = start(read_head(run.clone(), lease.source_root.clone())).await;
    let (Some(taken_from), Some(head_after_seed)) = (lease.taken_from.clone(), head_after_seed)
    else {
        return Ok(None);
    };
    if !lease.worktree {
        return Ok(Some(taken_from));
    }
    if head_after_seed != taken_from {
        let diff = run(WorkspaceCommandParams {
            max_output: Some(64.0 * 1024.0 * 1024.0),
            ..params(
                &[
                    "-C",
                    &lease.source_root,
                    "diff-tree",
                    "-r",
                    "-z",
                    "--name-only",
                    "--no-renames",
                    &taken_from,
                    &head_after_seed,
                ],
                &lease.source_root,
                60_000.0,
            )
        })
        .await?;
        // Unreadable: any of them may have been committed.
        let committed: Option<HashSet<&str>> =
            (diff.exit_code == 0).then(|| diff.stdout.split('\0').collect());
        for rel in lease.lease_seed.keys() {
            let parts: Vec<&str> = rel.split(path::SEP).collect();
            // A moved submodule pointer names the directory, not the files in it.
            let touched = committed.as_ref().is_none_or(|committed| {
                (1..=parts.len()).any(|end| {
                    let upto = parts.get(..end).unwrap_or_default().join("/");
                    committed.contains(upto.as_str())
                })
            });
            if touched {
                set_stamp(&mut lease.source_seed.borrow_mut(), rel, UNVOUCHED);
            }
        }
    }
    // `return readHead(...)`.
    Ok(start(read_head(run, lease.workspace_path)).await)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedVerdict {
    Same,
    Different,
    Unknown,
}

impl SeedVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            SeedVerdict::Same => "same",
            SeedVerdict::Different => "different",
            SeedVerdict::Unknown => "unknown",
        }
    }
}

/// How the project's copy compares to the commit the lease was taken from, by object id.
pub async fn seed_head_verdict(
    run: WorkspaceCommandRunner,
    source_root: String,
    seed_head: Option<String>,
    rel: String,
    target: String,
) -> SeedVerdict {
    let Some(seed_head) = seed_head.filter(|head| !head.is_empty()) else {
        return SeedVerdict::Unknown;
    };
    // Git names a path with `/`.
    let rel = rel.replace(path::SEP, "/");
    let git = |args: &[&str]| {
        let mut all = vec!["-C", source_root.as_str()];
        all.extend_from_slice(args);
        start(run(params(&all, &source_root, 15_000.0)))
    };
    let at_seed = git(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{seed_head}:{rel}"),
    ]);
    let now = git(&["hash-object", &format!("--path={rel}"), "--", &target]);
    let Ok(both) = try_all(vec![at_seed, now]).await else {
        return SeedVerdict::Unknown;
    };
    let [at_seed, now] = both.as_slice() else {
        return SeedVerdict::Unknown;
    };
    if at_seed.exit_code != 0 || now.exit_code != 0 {
        return SeedVerdict::Unknown;
    }
    let (seed_id, now_id) = (trim(&at_seed.stdout), trim(&now.stdout));
    if !is_object_id(seed_id, 40..=64) || !is_object_id(now_id, 40..=64) {
        return SeedVerdict::Unknown;
    }
    if seed_id == now_id {
        SeedVerdict::Same
    } else {
        SeedVerdict::Different
    }
}
