//! `skills/skill-installer.ts`: the installation shared by the CLI and the dashboard.

use std::future::ready;

use sb_js::{JsString, Regex, path, whatwg_url::parse_url};
use sb_log::node_fs::named;
use sb_proc::utils::execFileNoThrow::exec_file_no_throw_with;
use sb_rt::start;

use super::skill_config::set_skill_enabled;
use super::skill_pin::record_pinned_commit;
use super::{World, remove_all};
use crate::error::SkillError;

/// Whether a skill name holds only safe characters.
pub fn is_valid_skill_name(name: &str) -> bool {
    let matches =
        |pattern: &str| Regex::new(pattern, "").is_ok_and(|mut re| re.test(name).unwrap_or(false));
    matches("^[a-zA-Z0-9._-]+$") && !matches(r"^\.+$")
}

/// Only HTTPS: the other git protocols can run commands or read local files.
pub fn is_valid_repo_url(url: &str) -> bool {
    parse_url(url, None).is_some_and(|u| u.protocol == "https:")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallResult {
    pub success: bool,
    pub error: Option<JsString>,
    pub target_dir: Option<String>,
    /// The commit the installed skill was pinned at.
    pub pinned_sha: Option<String>,
}

fn refused(error: impl Into<JsString>) -> Result<InstallResult, SkillError> {
    Ok(InstallResult {
        error: Some(error.into()),
        ..InstallResult::default()
    })
}

/// Validate, verify git, check not installed, shallow clone, require SKILL.md, pin, enable.
pub async fn install_skill_from_repo(
    world: World,
    name: String,
    repo_url: String,
) -> Result<InstallResult, SkillError> {
    if !is_valid_skill_name(&name) {
        return refused(
            format!(
                "Invalid skill name: \"{name}\". Only alphanumeric, hyphen, underscore, and dot \
                 are allowed."
            )
            .as_str(),
        );
    }
    if !is_valid_repo_url(&repo_url) {
        return refused("Only HTTPS repository URLs are allowed.");
    }
    let git = |args: Vec<String>, timeout: Option<f64>, env: Vec<(String, String)>| {
        exec_file_no_throw_with(world.host.clone(), "git", &args, timeout, Some(&env), None)
    };
    let check = git(vec!["--version".to_owned()], None, Vec::new()).await?;
    if check.exit_code != 0 {
        return refused("git is not installed or not in PATH.");
    }
    // The managed directory is resolved as a whole: the loader scans one directory.
    let target_dir = path::join(&[&world.strada_home_entry("skills"), &name]);

    if ready(std::fs::metadata(named(&target_dir)))
        .await
        .is_ok_and(|s| s.is_dir())
    {
        return refused(
            format!(
                "Skill \"{name}\" is already installed at {target_dir}. Use update or remove first."
            )
            .as_str(),
        );
    }

    let cloned = git(
        ["clone", "--depth", "1", "--", &repo_url, &target_dir]
            .map(str::to_owned)
            .to_vec(),
        Some(60_000.0),
        vec![("GIT_ALLOW_PROTOCOL".to_owned(), "https".to_owned())],
    )
    .await?;
    if cloned.exit_code != 0 {
        let _ = ready(remove_all(&target_dir)).await;
        let mut message = JsString::from("Git clone failed: ");
        message.push(if cloned.stderr.is_empty() {
            &cloned.stdout
        } else {
            &cloned.stderr
        });
        return refused(message);
    }

    // A repository without SKILL.md is not a skill, and could never load.
    if ready(std::fs::metadata(named(&path::join(&[
        &target_dir,
        "SKILL.md",
    ]))))
    .await
    .is_err()
    {
        let _ = ready(remove_all(&target_dir)).await;
        return refused(
            format!(
                "Cloned repository has no SKILL.md at its root — not a skill. Nothing was \
                 installed or enabled ({repo_url})."
            )
            .as_str(),
        );
    }

    // Pinning is best-effort.
    let pinned_sha = start(record_pinned_commit(world.clone(), target_dir.clone()))
        .await
        .unwrap_or_default();

    // A clone that cannot be enabled would make a retry say "already installed": remove it.
    if let Err(error) = start(set_skill_enabled(world.clone(), name.clone(), true)).await {
        let removed = ready(remove_all(&target_dir)).await.is_ok();
        let message = if removed {
            format!(
                "Could not enable \"{name}\": {error}. The clone was removed; nothing was \
                 installed ({repo_url})."
            )
        } else {
            format!(
                "Could not enable \"{name}\": {error}. The clone could not be removed: \
                 {target_dir}; remove it before retrying."
            )
        };
        return refused(message.as_str());
    }

    Ok(InstallResult {
        success: true,
        error: None,
        target_dir: Some(target_dir),
        pinned_sha,
    })
}
