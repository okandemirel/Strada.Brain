//! `skills/skill-pin.ts`: the audit trail of remotely installed code. The commit installed, the
//! commit after each update, and a warning when a checkout's HEAD drifts from its pin.

use std::future::ready;

use sb_js::json::{Object, Value, parse, stringify_pretty};
use sb_js::template_string;
use sb_js::{DepthGuard, path, slice16};
use sb_proc::utils::execFileNoThrow::{Outcome, exec_file_no_throw_with};
use sb_rt::{Task, start};

use super::skill_import_scan::cwd;
use super::{World, read_text, to_iso_now, write_text};
use crate::error::SkillError;

const PIN_FILE: &str = ".strada-skill-pin.json";

#[derive(Clone, Debug, PartialEq)]
pub struct SkillPin {
    /// The exact commit this skill's code was pinned at.
    pub pinned_sha: String,
    /// As it is in the file: a text, unless something else wrote it.
    pub pinned_at_iso: Value,
}

/// The environment of every git command on a skill checkout: git stops at the skill's parent
/// instead of walking into an enclosing repository, and fetches over https only.
pub fn skill_git_env(skill_dir: &str) -> Vec<(String, String)> {
    vec![
        ("GIT_ALLOW_PROTOCOL".to_owned(), "https".to_owned()),
        (
            "GIT_CEILING_DIRECTORIES".to_owned(),
            path::dirname(&path::resolve(&[skill_dir], cwd)),
        ),
    ]
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

fn pin_path(skill_dir: &str) -> String {
    path::join(&[skill_dir, PIN_FILE])
}

/// The HEAD of the checkout, or `None` where there is none to read.
pub async fn read_current_git_sha(world: World, skill_dir: String) -> Option<String> {
    let args = strings(&["-C", &skill_dir, "rev-parse", "HEAD"]);
    let env = skill_git_env(&skill_dir);
    let found = exec_file_no_throw_with(
        world.host.clone(),
        "git",
        &args,
        Some(10_000.0),
        Some(&env),
        None,
    )
    .await
    .ok()?;
    if found.exit_code != 0 {
        return None;
    }
    let out = found.stdout.to_string_lossy();
    let trimmed = sb_js::trim(&out);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// `skill update`: fast-forwards the skill's own checkout.
pub fn pull_skill_checkout(world: &World, skill_dir: &str) -> Task<Outcome> {
    exec_file_no_throw_with(
        world.host.clone(),
        "git",
        &strings(&[
            "-C",
            skill_dir,
            "pull",
            "--ff-only",
            "--no-recurse-submodules",
        ]),
        Some(60_000.0),
        Some(&skill_git_env(skill_dir)),
        None,
    )
}

pub async fn write_pin(skill_dir: String, sha: String) -> Result<(), SkillError> {
    let mut pin = Object::new();
    pin.insert("pinnedSha", sha.as_str());
    pin.insert("pinnedAtIso", to_iso_now().as_str());
    let text = stringify_pretty(&Value::Object(pin), "  ")?;
    ready(write_text(&pin_path(&skill_dir), &text)).await
}

/// Records the current HEAD as the pin; `None` when the directory is no git checkout.
pub async fn record_pinned_commit(
    world: World,
    skill_dir: String,
) -> Result<Option<String>, SkillError> {
    let sha = start(read_current_git_sha(world, skill_dir.clone())).await;
    if let Some(sha) = &sha {
        start(write_pin(skill_dir, sha.clone())).await?;
    }
    Ok(sha)
}

pub async fn read_pin(skill_dir: String) -> Option<SkillPin> {
    let raw = ready(read_text(&pin_path(&skill_dir))).await.ok()?;
    let parsed = parse(&raw).ok()?;
    let pinned_sha = parsed.get("pinnedSha")?.as_str()?.to_string_lossy();
    let pinned_at_iso = match parsed.get("pinnedAtIso") {
        None | Some(Value::Null | Value::Undefined) => "".into(),
        Some(other) => other.clone(),
    };
    Some(SkillPin {
        pinned_sha,
        pinned_at_iso,
    })
}

/// The warning for a checkout whose code cannot be shown to be what was pinned; `None` when the
/// pin was measured and matches, or the skill was never pinned.
pub async fn describe_pin_drift(
    world: World,
    skill_dir: String,
    name: String,
) -> Result<Option<String>, SkillError> {
    let Some(pin) = start(read_pin(skill_dir.clone())).await else {
        return Ok(None);
    };
    let head = start(read_current_git_sha(world, skill_dir.clone())).await;
    let short = |sha: &str| slice16(sha, 0, Some(9)).into_owned();
    let pinned_at = || template_string(&pin.pinned_at_iso, &mut DepthGuard::new(2000));
    let Some(head) = head else {
        return Ok(Some(format!(
            "Skill \"{name}\" was pinned at {} (pinned {}) but its git HEAD could not be read \
             (not a git checkout, or git unavailable/failed) — the code about to execute cannot \
             be verified against its pin. Inspect {skill_dir} or reinstall the skill.",
            short(&pin.pinned_sha),
            pinned_at()?
        )));
    };
    if head == pin.pinned_sha {
        return Ok(None);
    }
    Ok(Some(format!(
        "Skill \"{name}\" is checked out at {} but was pinned at {} (pinned {}). Its code changed \
         without a recorded update and will execute with full process privileges — verify the \
         source or run `strada skill update {name}` to re-pin.",
        short(&head),
        short(&pin.pinned_sha),
        pinned_at()?
    )))
}
