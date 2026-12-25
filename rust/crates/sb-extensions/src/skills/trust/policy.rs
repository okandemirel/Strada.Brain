//! Whether a workspace skill's code may be imported, or its body go into every prompt.

use sb_js::number::number_to_string;
use sb_js::slice16;
use sb_rt::start;

use super::identity::{project_identity, skill_key};
use super::scan::{Limit, SkillScanLimitBreach, SkillScanLimits, scan_skill_content};
use super::store::{TrustedSkillRecord, read_trusted_record, trusted_skills_db_path};
use crate::error::SkillError;
use crate::skills::World;
use crate::skills::skill_entry_point::{SKILL_ENTRY_POINTS, entry_points};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillTrustVerdict {
    pub trusted: bool,
    /// Why not; `None` when trusted.
    pub reason: Option<String>,
    /// `None` when the scan produced no hash, or there is no code.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillInjectionVerdict {
    Approved,
    Refused(String),
}

pub(crate) fn limit_refusal(breach: &SkillScanLimitBreach) -> String {
    let max = number_to_string(breach.max);
    let what = match breach.limit {
        Limit::Files => format!("more than {max} files"),
        Limit::Bytes => format!("more than {max} bytes"),
        Limit::Depth => format!("nesting deeper than {max} levels"),
    };
    format!(
        "Workspace skill exceeds the scan limit ({}: {what}, reached at {}), so its content \
         cannot be hashed; shrink the skill directory to approve it",
        breach.limit.as_str(),
        breach.at
    )
}

pub(crate) fn symlink_refusal(symlinks: &[String], what: &str) -> String {
    format!(
        "Workspace skill holds symlinked {what}, which cannot be approved (its target can change \
         without the hash changing): {}",
        symlinks.join(", ")
    )
}

pub(crate) fn outside_import_refusal(found: &[String]) -> String {
    let shown = if found.len() > 8 {
        let mut first: Vec<String> = found.iter().take(8).cloned().collect();
        first.push(format!("and {} more", found.len() - 8));
        first.join(", ")
    } else {
        found.join(", ")
    };
    format!(
        "Workspace skill loads code from outside its directory, or from a file the scan does not \
         read, which the approval cannot cover (only node: built-ins other than node:module, and \
         literal relative imports that never climb out of the skill directory or into .git and \
         name a JavaScript/TypeScript, extensionless, .json or .node file the skill holds, can \
         be approved; require may appear only as a direct call with a literal, no property of \
         module but exports and require is read, and comments and strings are read too; a \
         package.json \"main\" is held to the same rule; vendor or bundle dependencies into the \
         skill): {shown}"
    )
}

pub(crate) fn entry_case_refusal(entry_point: &str) -> String {
    format!(
        "Workspace skill entry point \"{entry_point}\" is not named exactly {}, so it will not \
         be loaded and cannot be approved; rename it",
        entry_points(" or ")
    )
}

/// Why `record` does not cover the current content, or `None` when it does.
fn record_mismatch(record: &TrustedSkillRecord, sha256: &str, file_count: usize) -> Option<String> {
    let count = file_count as f64;
    if record.sha256 == sha256 && record.file_count.is_none_or(|c| c == count) {
        return None;
    }
    let files = record.file_count.map_or_else(String::new, |before| {
        format!(", {} -> {file_count} file(s)", number_to_string(before))
    });
    Some(format!(
        "sha256 {} -> {}{files}",
        slice16(&record.sha256, 0, Some(12)),
        slice16(sha256, 0, Some(12))
    ))
}

/// A skill over the scan budget is never trusted; one with no entry point imports nothing and is
/// trusted; symlinks, a differently-cased entry point or outside imports are never trusted;
/// otherwise a record must cover the content as it is.
pub async fn assess_workspace_skill_trust(
    world: World,
    project_root: String,
    skill_path: String,
    skill_name: String,
    limits: Option<SkillScanLimits>,
) -> Result<SkillTrustVerdict, SkillError> {
    let scan = start(scan_skill_content(skill_path.clone(), limits)).await?;
    let verdict = |trusted, sha256, reason| {
        Ok(SkillTrustVerdict {
            trusted,
            reason,
            sha256,
        })
    };
    if let Some(breach) = scan.as_ref().and_then(|s| s.exceeded.as_ref()) {
        return verdict(false, None, Some(limit_refusal(breach)));
    }
    let Some((scan, entry_point)) = scan.and_then(|s| s.entry_point.clone().map(|e| (s, e))) else {
        return verdict(true, None, None);
    };
    let sha256 = scan.sha256.clone().unwrap_or_default();
    let refused = |reason| verdict(false, Some(sha256.clone()), Some(reason));
    if !SKILL_ENTRY_POINTS.contains(&entry_point.as_str()) {
        return refused(entry_case_refusal(&entry_point));
    }
    let project_id = start(project_identity(project_root)).await;
    let how_to = format!(
        "run `strada skill trust {skill_name}` in {project_id} to approve it (recorded in {})",
        trusted_skills_db_path(&world)
    );
    if !scan.symlinks.is_empty() {
        return refused(symlink_refusal(&scan.symlinks, "code"));
    }
    if !scan.outside_imports.is_empty() {
        return refused(outside_import_refusal(&scan.outside_imports));
    }
    let key = start(skill_key(project_id.clone(), skill_path)).await;
    let Some(record) = read_trusted_record(&world, &project_id, &key)? else {
        return refused(format!(
            "Workspace skill code is not approved for this project — {how_to}"
        ));
    };
    if let Some(changed) = record_mismatch(&record, &sha256, scan.file_count) {
        return refused(format!(
            "Workspace skill content changed since approval ({changed}) — {how_to}"
        ));
    }
    verdict(true, Some(sha256), None)
}

/// Whether `inject: always` of a workspace skill is approved for its current content.
pub async fn assess_workspace_skill_injection(
    world: World,
    project_root: String,
    skill_path: String,
    skill_name: String,
    limits: Option<SkillScanLimits>,
) -> Result<SkillInjectionVerdict, SkillError> {
    let scan = start(scan_skill_content(skill_path.clone(), limits)).await?;
    let refused = |reason| Ok(SkillInjectionVerdict::Refused(reason));
    let Some(scan) = scan else {
        return refused(format!(
            "Workspace skill {skill_path} has no readable content"
        ));
    };
    if let Some(breach) = &scan.exceeded {
        return refused(limit_refusal(breach));
    }
    if !scan.symlinks.is_empty() {
        return refused(symlink_refusal(&scan.symlinks, "content"));
    }
    let project_id = start(project_identity(project_root)).await;
    let how_to = format!(
        "run `strada skill trust {skill_name}` in {project_id} to approve it; until then its \
         body is included only when a task names the skill or one of its triggers"
    );
    let key = start(skill_key(project_id.clone(), skill_path)).await;
    let Some(record) = read_trusted_record(&world, &project_id, &key)? else {
        return refused(format!(
            "Workspace skill asks for inject: always (its body in every prompt), which is not \
             approved for this project — {how_to}"
        ));
    };
    let sha256 = scan.sha256.unwrap_or_default();
    if let Some(changed) = record_mismatch(&record, &sha256, scan.file_count) {
        return refused(format!(
            "Workspace skill content changed since its approval ({changed}) — {how_to}"
        ));
    }
    Ok(SkillInjectionVerdict::Approved)
}
