//! `agents/multi/lease-head-guard.ts`: a worktree lease holds the worker's work only while it
//! stands on the history it was seeded on.

use sb_js::{JsError, path};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::start;

use super::git::{params, words};
use super::lease_commit_list::LEASE_SEED_EMAIL;
use super::lease_head_log::{HeadMove, read_head_log, wrote_a_commit};
use super::lease_seed_sidecar::{LeaseBaseline, as_record};
use super::workspace_lease_manager::WorkspaceCommandRunner;
use crate::error::Result;
use crate::re::{fixed, test};

fixed!(SWITCH, r"^(checkout|reset): ", "");

/// Whether HEAD was switched or reset onto a commit the lease neither was seeded with nor made.
/// Read off its reflog, newest first, back to the baseline.
fn left_its_baseline(
    log: &[HeadMove],
    baseline: Option<&str>,
) -> std::result::Result<bool, JsError> {
    let mut i = 0;
    while let Some(head_move) = log.get(i) {
        if Some(head_move.sha.as_str()) == baseline {
            return Ok(false);
        }
        // A switch that moved nothing (`checkout -b`, `stash`) brought nothing in.
        if !test(&SWITCH, &head_move.subject)?
            || log.get(i + 1).is_some_and(|next| next.sha == head_move.sha)
        {
            i += 1;
            continue;
        }
        // Back onto a commit of its own: judge what that one was made on.
        let mut own = None;
        for (at, m) in log.iter().enumerate().skip(i + 1) {
            if m.sha == head_move.sha && wrote_a_commit(&m.subject)? {
                own = Some(at);
                break;
            }
        }
        match own {
            Some(own) => i = own,
            None => return Ok(true),
        }
    }
    Ok(false)
}

/// `text.split(/\s+/)`, the empty fields at its ends included.
fn split_on_space(text: &str) -> Vec<&str> {
    let mut fields = words(text);
    if text.starts_with(sb_js::is_js_space) {
        fields.insert(0, "");
    }
    if text.is_empty() || text.ends_with(sb_js::is_js_space) {
        fields.push("");
    }
    fields
}

/// Nothing when the lease may be published, else the moves of its HEAD. `baseline` is the text
/// the sidecar holds; `recorded` is it when it is a string.
async fn switched_away(
    run: WorkspaceCommandRunner,
    workspace_path: String,
    baseline: String,
    recorded: Option<String>,
    timeout_ms: f64,
) -> Result<Option<Vec<HeadMove>>> {
    let trees = run(params(
        &[
            "-C",
            &workspace_path,
            "rev-parse",
            "HEAD^{tree}",
            &format!("{baseline}^{{tree}}"),
        ],
        &workspace_path,
        timeout_ms,
    ))
    .await?;
    let fields = split_on_space(&trees.stdout);
    let (now, seeded) = (fields.first(), fields.get(1));
    // Another commit with the very same files moved nothing.
    if trees.exit_code == 0 && now.is_some() && now == seeded {
        return Ok(None);
    }
    let log = start(read_head_log(run, workspace_path, timeout_ms)).await?;
    Ok(left_its_baseline(&log, recorded.as_deref())?.then_some(log))
}

/// Why a lease must not be published, or nothing when it may. The newest commit made in a
/// refused lease goes onto a salvage branch.
pub async fn switched_lease_refusal(
    run: WorkspaceCommandRunner,
    project_root: String,
    workspace_path: String,
    baseline: Option<LeaseBaseline>,
    timeout_ms: f64,
) -> Result<Option<String>> {
    let Some(baseline) = baseline else {
        return Ok(None);
    };
    let mut log = start(switched_away(
        run.clone(),
        workspace_path.clone(),
        baseline.commit.clone(),
        Some(baseline.commit.clone()),
        timeout_ms,
    ))
    .await?;
    // A submodule is a checkout of its own, published file by file with the rest.
    for (sub_path, head) in as_record(&baseline.submodules).unwrap_or_default().iter() {
        if log.is_some() {
            continue;
        }
        let sub = path::join(&[&workspace_path, &sub_path.to_string_lossy()]);
        let text = sb_js::template_string(head, &mut sb_js::DepthGuard::new(1000))?;
        let recorded = head.as_str().map(|s| s.to_string_lossy());
        log = start(switched_away(run.clone(), sub, text, recorded, timeout_ms))
            .await?
            .map(|_| Vec::new());
    }
    let Some(log) = log else {
        return Ok(None);
    };
    // Its own commits only: a submodule's stay in the lease, which is kept.
    let mut made = None;
    for m in &log {
        if wrote_a_commit(&m.subject)? && m.author_email != LEASE_SEED_EMAIL {
            made = Some(m);
            break;
        }
    }
    let mut kept = String::new();
    if let Some(made) = made {
        let branch = format!(
            "lease-salvage/{}-before-switch",
            path::basename(&workspace_path)
        );
        let result = run(params(
            &["-C", &project_root, "branch", "--force", &branch, &made.sha],
            &project_root,
            timeout_ms,
        ))
        .await?;
        if result.exit_code == 0 {
            kept = format!("; its commits are on {branch}");
        }
    }
    let meta: Meta = [
        ("workspacePath", MetaValue::from(workspace_path.as_str())),
        ("kept", MetaValue::from(kept.as_str())),
    ]
    .into_iter()
    .collect();
    get_logger_safe().warn(
        "Lease NOT published — its checkout was switched to another branch or commit",
        Some(meta),
    )?;
    Ok(Some(format!(
        "(the whole commit): the workspace was switched to another branch or commit, so its files are not this run's work on the project — nothing was published{kept}"
    )))
}
