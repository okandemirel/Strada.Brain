//! Which copy of a name wins, and when `inject: always` of a workspace skill is honoured.

use std::collections::HashMap;

use hashlink::LinkedHashMap;
use sb_contracts::skills::types::{SkillInject, SkillTier};
use sb_js::path;
use sb_log::get_logger_safe;
use sb_rt::start;

use crate::skills::World;
use crate::skills::skill_loader::DiscoveredSkill;
use crate::skills::skill_trust::{
    SkillInjectionVerdict, SkillTrustVerdict, assess_workspace_skill_injection,
    assess_workspace_skill_trust,
};

/// The folder two above a skill's: the project of a `<root>/skills/<name>` layout.
pub(crate) fn project_of(skill_path: &str) -> String {
    path::dirname(&path::dirname(skill_path))
}

/// One skill per name, where a workspace skill (content of the checkout) displaces a managed,
/// bundled or extra skill of the same name only when its code is approved for the project. The
/// verdicts computed are kept in `trust`.
pub async fn resolve_shadowed_skills(
    world: World,
    discovered: Vec<DiscoveredSkill>,
    project_root: Option<String>,
    trust: std::rc::Rc<std::cell::RefCell<HashMap<String, SkillTrustVerdict>>>,
) -> Vec<DiscoveredSkill> {
    let mut by_name: LinkedHashMap<String, Vec<DiscoveredSkill>> = LinkedHashMap::new();
    for skill in discovered {
        // As `Map`: a name keeps the place it was first seen at (hashlink's `entry` would move it).
        match by_name.get_mut(&skill.manifest.name) {
            Some(group) => group.push(skill),
            None => {
                by_name.insert(skill.manifest.name.clone(), vec![skill]);
            }
        }
    }

    let mut winners = Vec::new();
    for (name, group) in by_name {
        let mut group = group.into_iter();
        let Some(first) = group.next() else { continue };
        let fallback = group.next();
        let Some(fallback) = fallback.filter(|_| first.tier == SkillTier::Workspace) else {
            winners.push(first);
            continue;
        };
        let root = project_root
            .clone()
            .unwrap_or_else(|| project_of(&first.path));
        let assessed = start(assess_workspace_skill_trust(
            world.clone(),
            root,
            first.path.clone(),
            name.clone(),
            None,
        ))
        .await;
        // An unreadable skill cannot prove its approval.
        let approved = match assessed {
            Ok(verdict) => {
                let approved = verdict.trusted && verdict.sha256.is_some();
                trust.borrow_mut().insert(first.path.clone(), verdict);
                approved
            }
            Err(_) => false,
        };
        if approved {
            winners.push(first);
            continue;
        }
        let _ = get_logger_safe().warn(
            format!(
                "Workspace skill \"{name}\" at {} is not approved for this project, so it does \
                 not replace the {} skill of the same name",
                first.path, fallback.tier
            )
            .as_str(),
            None,
        );
        winners.push(fallback);
    }
    winners
}

/// Why `inject: always` of this skill is not honoured, or `None`. Fails closed. A trusted
/// verdict with a hash covers SKILL.md; a body-only skill needs its own approval.
pub async fn withheld_inject_reason(
    world: World,
    skill: DiscoveredSkill,
    project_root: String,
    trust: SkillTrustVerdict,
) -> Option<String> {
    if skill.tier != SkillTier::Workspace || skill.manifest.inject != Some(SkillInject::Always) {
        return None;
    }
    if trust.trusted && trust.sha256.is_some() {
        return None;
    }
    let assessed = start(assess_workspace_skill_injection(
        world,
        project_root,
        skill.path.clone(),
        skill.manifest.name.clone(),
        None,
    ))
    .await;
    let reason = match assessed {
        Ok(SkillInjectionVerdict::Approved) => return None,
        Ok(SkillInjectionVerdict::Refused(reason)) => reason,
        Err(error) => format!("its approval could not be read: {error}"),
    };
    let _ = get_logger_safe().warn(
        format!(
            "Skill \"{}\": inject: always is not honoured — {reason}",
            skill.manifest.name
        )
        .as_str(),
        None,
    );
    Some(reason)
}
