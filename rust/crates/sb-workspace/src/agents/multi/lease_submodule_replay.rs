//! `agents/multi/lease-submodule-replay.ts`: replay of the commits a worker made inside a
//! submodule of its lease.

use sb_js::json::Object;
use sb_js::{path, trim};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::start;

use super::git::{clip, params, words};
use super::lease_head_log::all_made_in;
use super::workspace_commit_result::SubmoduleReplay;
use super::workspace_lease_manager::{WorkspaceCommandFuture, WorkspaceCommandRunner};
use crate::error::Result;
use crate::fsx;
use sb_security::security::framework_package_path::is_framework_package_path;

/// The paths of the lease's submodules, as its `.gitmodules` names them.
pub async fn list_submodule_paths(
    command_runner: WorkspaceCommandRunner,
    workspace_path: String,
    timeout_ms: f64,
) -> Result<Vec<String>> {
    if !fsx::exists(&path::join(&[&workspace_path, ".gitmodules"])) {
        return Ok(Vec::new());
    }
    let listing = command_runner(params(
        &[
            "-C",
            &workspace_path,
            "config",
            "--file",
            ".gitmodules",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ],
        &workspace_path,
        timeout_ms,
    ))
    .await?;
    if listing.exit_code != 0 {
        return Ok(Vec::new());
    }
    Ok(listing
        .stdout
        .split('\n')
        .map(|line| {
            let line = trim(line);
            words(line).get(1..).unwrap_or_default().join(" ")
        })
        .filter(|name| !name.is_empty())
        .collect())
}

fn warn<const N: usize>(message: &str, fields: [(&str, MetaValue); N]) -> Result<()> {
    let meta: Meta = fields.into_iter().collect();
    get_logger_safe().warn(message, Some(meta))?;
    Ok(())
}

/// Commits the agent made inside a submodule of its worktree: fetched into the project's
/// submodule repository, whose HEAD and index follow when nothing diverged. Nothing is
/// force-moved. `baselines` maps a submodule's path to the commit its lease started from.
pub async fn replay_submodule_commits(
    command_runner: WorkspaceCommandRunner,
    source_root: String,
    workspace_path: String,
    timeout_ms: f64,
    baselines: Option<Object>,
) -> Result<Vec<SubmoduleReplay>> {
    let mut out: Vec<SubmoduleReplay> = Vec::new();
    let paths = start(list_submodule_paths(
        command_runner.clone(),
        workspace_path.clone(),
        timeout_ms,
    ))
    .await?;
    for sub_path in paths {
        let lease_sub = path::join(&[&workspace_path, &sub_path]);
        let project_sub = path::join(&[&source_root, &sub_path]);
        if !fsx::exists(&path::join(&[&lease_sub, ".git"]))
            || !fsx::exists(&path::join(&[&project_sub, ".git"]))
        {
            continue;
        }
        let run = |cwd: &str, args: &[&str]| -> WorkspaceCommandFuture {
            let mut all = vec!["-C", cwd];
            all.extend_from_slice(args);
            command_runner(params(&all, cwd, timeout_ms))
        };
        let head = ["rev-parse", "--verify", "HEAD"];
        let lease_head = trim(&run(&lease_sub, &head).await?.stdout).to_owned();
        let project_head = trim(&run(&project_sub, &head).await?.stdout).to_owned();
        let recorded = baselines.as_ref().and_then(|b| b.get(sub_path.as_str()));
        let baseline = match recorded {
            Some(value) => Some(sb_js::template_string(
                value,
                &mut sb_js::DepthGuard::new(1000),
            )?),
            None => None,
        };
        if lease_head.is_empty()
            || project_head.is_empty()
            || lease_head == project_head
            || recorded
                .and_then(|v| v.as_str())
                .is_some_and(|b| *b == lease_head.as_str())
        {
            continue;
        }
        let mut skip = |note: Option<String>, replayed: f64| {
            out.push(SubmoduleReplay {
                path: sub_path.clone(),
                replayed,
                note,
            });
        };
        // A framework submodule is upstream's code at a recorded commit.
        if is_framework_package_path(&sub_path)? {
            skip(
                Some(
                    "a Strada framework package — agent commits in it are not replayed".to_owned(),
                ),
                0.0,
            );
            warn(
                "Lease submodule commits NOT replayed — a Strada framework package",
                [("submodule", MetaValue::from(sub_path.as_str()))],
            )?;
            continue;
        }
        let branch = format!("lease-salvage/{}", path::basename(&workspace_path));
        let keep_aside = |why: &str| {
            let fetch = run(
                &project_sub,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "fetch",
                    "-q",
                    &lease_sub,
                    &format!("+{lease_head}:refs/heads/{branch}"),
                ],
            );
            let (why, branch, sub_path) = (why.to_owned(), branch.clone(), sub_path.clone());
            start(async move {
                let kept = fetch.await?;
                let place = if kept.exit_code == 0 {
                    format!("kept on {branch}")
                } else {
                    format!(
                        "could not be kept: {}",
                        clip(&kept.stderr, 160).to_string_lossy()
                    )
                };
                let note =
                    format!("{why} — the lease's submodule commits were not replayed; {place}");
                warn(
                    "Lease submodule commits NOT replayed",
                    [
                        ("submodule", MetaValue::from(sub_path)),
                        ("why", MetaValue::from(why)),
                        ("branch", MetaValue::from(branch)),
                        ("kept", MetaValue::from(kept.exit_code == 0)),
                    ],
                )?;
                Ok::<String, crate::error::Error>(note)
            })
        };
        let lost = match &baseline {
            None => true,
            Some(baseline) => {
                let args = ["merge-base", "--is-ancestor", baseline, &project_head];
                run(&project_sub, &args).await?.exit_code != 0
            }
        };
        if lost {
            let why = if baseline.is_none() {
                "where the lease's commits start is unknown"
            } else {
                "the project's submodule no longer holds the commit the lease was built on"
            };
            let note = keep_aside(why).await?;
            skip(Some(note), 0.0);
            continue;
        }
        let range = format!("{project_head}..{lease_head}");
        let ahead = run(&lease_sub, &["rev-list", "--reverse", &range]).await?;
        let shas: Vec<String> = if ahead.exit_code == 0 {
            words(&ahead.stdout)
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        };
        if shas.is_empty() {
            skip(
                Some(
                    "the lease's submodule head is not ahead of the project's — nothing to replay"
                        .to_owned(),
                ),
                0.0,
            );
            continue;
        }
        let count = shas.len() as f64;
        let behind = run(
            &lease_sub,
            &["merge-base", "--is-ancestor", &project_head, &lease_head],
        )
        .await?;
        if behind.exit_code != 0 {
            skip(
                Some(format!(
                    "the project's submodule head {} moved away from the lease's base — {} commit(s) left in the lease's submodule",
                    sb_js::slice16(&project_head, 0, Some(8)),
                    shas.len()
                )),
                0.0,
            );
            warn(
                "Lease submodule commits NOT replayed — heads diverged",
                [
                    ("submodule", MetaValue::from(sub_path.as_str())),
                    ("commits", MetaValue::from(count)),
                ],
            )?;
            continue;
        }
        let made = start(all_made_in(
            command_runner.clone(),
            lease_sub.clone(),
            shas,
            timeout_ms,
        ))
        .await?;
        if !made {
            let note = keep_aside(
                "the lease's submodule holds commits that were not made in it and that the project's does not",
            )
            .await?;
            skip(Some(note), 0.0);
            continue;
        }
        let fetched = run(
            &project_sub,
            &[
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "-q",
                &lease_sub,
                &lease_head,
            ],
        )
        .await?;
        if fetched.exit_code != 0 {
            skip(
                Some(format!(
                    "fetch from the lease's submodule failed: {}",
                    clip(&fetched.stderr, 160).to_string_lossy()
                )),
                0.0,
            );
            warn(
                "Lease submodule commits NOT replayed — fetch failed",
                [
                    ("submodule", MetaValue::from(sub_path.as_str())),
                    ("stderr", MetaValue::from(clip(&fetched.stderr, 200))),
                ],
            )?;
            continue;
        }
        // HEAD and index follow; the working tree was written by the copy-back.
        let moved = run(&project_sub, &["reset", "-q", "--mixed", &lease_head]).await?;
        if moved.exit_code != 0 {
            skip(
                Some(format!(
                    "could not move the project's submodule head: {}",
                    clip(&moved.stderr, 160).to_string_lossy()
                )),
                0.0,
            );
            continue;
        }
        skip(None, count);
        let meta: Meta = [
            ("submodule", MetaValue::from(sub_path.as_str())),
            ("commits", MetaValue::from(count)),
            ("head", MetaValue::from(sb_js::slice16(&lease_head, 0, Some(8)).into_owned())),
            (
                "note",
                MetaValue::from("the parent's submodule pointer is left as an uncommitted change for the next project commit"),
            ),
        ]
        .into_iter()
        .collect();
        get_logger_safe().info(
            "Lease submodule commits replayed into the project's submodule",
            Some(meta),
        )?;
    }
    Ok(out)
}
