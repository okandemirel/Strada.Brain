//! Recording and removing an approval.

use std::future::ready;

use sb_js::path;
use sb_rt::start;

use super::identity::{project_identity, skill_key};
use super::policy::{entry_case_refusal, limit_refusal, outside_import_refusal, symlink_refusal};
use super::scan::{SkillContentScan, SkillScanLimits, scan_skill_content};
use super::store::{TrustedSkillRecord, trusted_skills_db_path, with_trust_store};
use crate::error::SkillError;
use crate::skills::frontmatter_parser::parse_frontmatter;
use crate::skills::skill_entry_point::{SKILL_ENTRY_POINTS, entry_points};
use crate::skills::{World, read_text, to_iso_now};

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalResult {
    pub project_id: String,
    pub skill_key: String,
    pub sha256: String,
    pub file_count: usize,
    pub record_path: String,
}

fn cannot(skill_path: &str, why: &str) -> SkillError {
    SkillError::Refused(format!("Cannot approve {skill_path}: {why}"))
}

/// Records the skill's current content as approved for this project.
pub async fn approve_workspace_skill(
    world: World,
    project_root: String,
    skill_path: String,
    limits: Option<SkillScanLimits>,
) -> Result<ApprovalResult, SkillError> {
    let scan = start(scan_skill_content(skill_path.clone(), limits)).await?;
    if let Some(breach) = scan.as_ref().and_then(|s| s.exceeded.as_ref()) {
        return Err(cannot(&skill_path, &limit_refusal(breach)));
    }
    let entry_point = scan.as_ref().and_then(|s| s.entry_point.clone());
    let Some((scan, entry_point)) = scan.clone().zip(entry_point) else {
        // A body-only skill executes nothing, but `inject: always` still needs an approval.
        if let Some(scan) = scan
            && start(declares_inject_always(skill_path.clone())).await
        {
            return start(record_body_only_approval(
                world,
                project_root,
                skill_path,
                scan,
            ))
            .await;
        }
        return Err(SkillError::Refused(format!(
            "Nothing to approve: {skill_path} has no entry point ({}), so no code of it is \
             executed, and it does not ask for inject: always",
            entry_points("/")
        )));
    };
    if !SKILL_ENTRY_POINTS.contains(&entry_point.as_str()) {
        return Err(cannot(&skill_path, &entry_case_refusal(&entry_point)));
    }
    if !scan.symlinks.is_empty() {
        return Err(cannot(
            &skill_path,
            &symlink_refusal(&scan.symlinks, "code"),
        ));
    }
    if !scan.outside_imports.is_empty() {
        return Err(cannot(
            &skill_path,
            &outside_import_refusal(&scan.outside_imports),
        ));
    }
    start(record_approval(world, project_root, skill_path, scan)).await
}

/// Approves `inject: always` of a body-only skill; it never approves code.
pub async fn approve_workspace_skill_injection(
    world: World,
    project_root: String,
    skill_path: String,
    limits: Option<SkillScanLimits>,
) -> Result<ApprovalResult, SkillError> {
    let scan = start(scan_skill_content(skill_path.clone(), limits)).await?;
    let Some(scan) = scan else {
        return Err(SkillError::Refused(format!(
            "Nothing to approve: {skill_path} has no readable content"
        )));
    };
    if let Some(breach) = &scan.exceeded {
        return Err(cannot(&skill_path, &limit_refusal(breach)));
    }
    if let Some(entry_point) = &scan.entry_point {
        return Err(SkillError::Refused(format!(
            "Cannot approve {skill_path} as knowledge only: it holds code ({entry_point}); \
             review it and run `strada skill trust`"
        )));
    }
    if !start(declares_inject_always(skill_path.clone())).await {
        return Err(SkillError::Refused(format!(
            "Nothing to approve: {skill_path} does not ask for inject: always"
        )));
    }
    start(record_body_only_approval(
        world,
        project_root,
        skill_path,
        scan,
    ))
    .await
}

async fn record_body_only_approval(
    world: World,
    project_root: String,
    skill_path: String,
    scan: SkillContentScan,
) -> Result<ApprovalResult, SkillError> {
    if !scan.symlinks.is_empty() {
        return Err(cannot(
            &skill_path,
            &symlink_refusal(&scan.symlinks, "content"),
        ));
    }
    start(record_approval(world, project_root, skill_path, scan)).await
}

async fn record_approval(
    world: World,
    project_root: String,
    skill_path: String,
    scan: SkillContentScan,
) -> Result<ApprovalResult, SkillError> {
    let project_id = start(project_identity(project_root)).await;
    let key = start(skill_key(project_id.clone(), skill_path)).await;
    let sha256 = scan.sha256.unwrap_or_default();
    let record = TrustedSkillRecord {
        sha256: sha256.clone(),
        file_count: Some(scan.file_count as f64),
        approved_at_iso: to_iso_now(),
    };
    with_trust_store(&world, |store| store.approve(&project_id, &key, &record))?;
    Ok(ApprovalResult {
        record_path: trusted_skills_db_path(&world),
        project_id,
        skill_key: key,
        sha256,
        file_count: scan.file_count,
    })
}

/// Whether the frontmatter of SKILL.md says `inject: always`.
async fn declares_inject_always(skill_path: String) -> bool {
    let Ok(raw) = ready(read_text(&path::join(&[&skill_path, "SKILL.md"]))).await else {
        return false;
    };
    parse_frontmatter(&raw)
        .get("inject")
        .and_then(sb_js::json::Value::as_str)
        .is_some_and(|s| s.to_string_lossy() == "always")
}

/// Removes the record for (project, skill); whether one existed.
pub async fn revoke_workspace_skill(
    world: World,
    project_root: String,
    skill_path: String,
) -> Result<bool, SkillError> {
    let project_id = start(project_identity(project_root)).await;
    let key = start(skill_key(project_id.clone(), skill_path)).await;
    with_trust_store(&world, |store| store.revoke(&project_id, &key))
}
