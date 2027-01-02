//! `skills/skill-loader.ts`: discovery over the tiers (workspace, managed, bundled, extra, in
//! that order of precedence) and the loading of a skill's tools.

use std::cell::Cell;
use std::future::ready;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::agents::tools::tool_interface::{ITool, namespace_runtime_tool};
use sb_contracts::skills::types::{SkillEntry, SkillManifest, SkillTier};
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_js::{JsString, path};
use sb_log::get_logger_safe;
use sb_rt::{Task, start};

use super::bundled::shipped_name;
use super::frontmatter_parser::parse_frontmatter;
use super::manifest::manifest_from;
use super::skill_entry_point::{entry_points, find_skill_entry_point};
use super::skill_pin::describe_pin_drift;
use super::{World, read_text};
use crate::error::SkillError;

#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredSkill {
    pub manifest: SkillManifest,
    pub tier: SkillTier,
    pub path: String,
    /// The markdown below the frontmatter.
    pub body: Option<JsString>,
}

impl DiscoveredSkill {
    /// The entry this skill would have, with the status and nothing said about it.
    pub(crate) fn entry(&self, status: sb_contracts::skills::types::SkillStatus) -> SkillEntry {
        SkillEntry {
            manifest: self.manifest.clone(),
            status,
            tier: self.tier,
            path: self.path.clone(),
            gate_reason: None,
            inject_withheld: None,
            body: None,
        }
    }
}

/// The exports of a skill's module: `default` and `tools` where each is an array.
#[derive(Clone, Default)]
pub struct ToolModule {
    pub default: Option<Vec<Rc<dyn ITool>>>,
    pub tools: Option<Vec<Rc<dyn ITool>>>,
}

/// The dynamic `import()` of a skill's entry point. `nonce` goes into the URL's query, so that a
/// module loaded before is read again.
pub trait ToolModuleImporter {
    fn import(&self, entry_path: &str, nonce: u64) -> Task<Result<ToolModule, SkillError>>;
}

/// What discovery and tool loading reach.
#[derive(Clone)]
pub struct LoaderWorld {
    pub world: World,
    /// The `bundled` folder that ships with the package.
    pub bundled_dir: String,
    pub importer: Rc<dyn ToolModuleImporter>,
}

/// Where the workspace skills of a project live.
pub fn workspace_skills_dir(project_root: &str) -> String {
    path::join(&[project_root, "skills"])
}

#[derive(Clone, Debug, Default)]
pub struct DiscoverOptions {
    /// Also return the lower-tier copies of a name, after the winners.
    pub include_shadowed: bool,
}

/// `(isDirectory, names)` of a tier's folder.
fn listing(dir: &str) -> Option<Vec<String>> {
    let entries = sb_js::dir::read_dir_sorted(dir).ok()?;
    Some(
        entries
            .into_iter()
            .map(|e| e.name)
            .filter(|n| !n.is_empty())
            .collect(),
    )
}

/// Every `<skill>/SKILL.md` of every tier. The higher tier wins a name.
pub async fn discover_skills(
    loader: LoaderWorld,
    project_root: Option<String>,
    extra_dirs: Option<Vec<String>>,
    options: DiscoverOptions,
) -> Vec<DiscoveredSkill> {
    let logger = get_logger_safe();
    let mut by_name: LinkedHashMap<String, DiscoveredSkill> = LinkedHashMap::new();
    let mut shadowed = Vec::new();

    let mut scan_list = Vec::new();
    if let Some(root) = project_root.filter(|r| !r.is_empty()) {
        scan_list.push((SkillTier::Workspace, workspace_skills_dir(&root)));
    }
    scan_list.push((SkillTier::Managed, loader.world.strada_home_entry("skills")));
    scan_list.push((SkillTier::Bundled, loader.bundled_dir.clone()));
    for dir in extra_dirs.into_iter().flatten() {
        scan_list.push((SkillTier::Extra, dir));
    }

    for (tier, dir) in scan_list {
        let Ok(found) = ready(std::fs::metadata(&dir)).await else {
            continue;
        };
        if !found.is_dir() {
            continue;
        }
        let Some(entries) = ready(listing(&dir)).await else {
            continue;
        };
        for entry in entries {
            let skill_dir = path::join(&[&dir, &entry]);
            let stat = ready(
                std::fs::symlink_metadata(&skill_dir)
                    .map_err(|e| SkillError::fs(&e, "lstat", Some(&skill_dir))),
            )
            .await;
            let stat = match stat {
                Ok(stat) => stat,
                Err(e) => {
                    let _ = logger.warn(
                        format!("Error scanning skill directory {skill_dir}: {e}").as_str(),
                        None,
                    );
                    continue;
                }
            };
            if stat.is_symlink() || !stat.is_dir() {
                continue;
            }
            let Ok(raw) = ready(read_text(&path::join(&[&skill_dir, "SKILL.md"]))).await else {
                continue;
            };
            let front = parse_frontmatter(&raw);
            let skip = |field: &str| {
                let _ = logger.warn(
                    format!(
                        "Skipping skill at {skill_dir}: missing or invalid \"{field}\" in SKILL.md"
                    )
                    .as_str(),
                    None,
                );
            };
            let text = |key: &str| {
                front
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            };
            // A bare `version: 1.0` is a number; both load paths read it as its text.
            let version = match front.get("version") {
                Some(Value::Number(n)) => Some(number_to_string(*n)),
                _ => text("version").map(JsString::to_string_lossy),
            };
            let Some(name) = text("name").map(JsString::to_string_lossy) else {
                skip("name");
                continue;
            };
            let Some(version) = version.filter(|v| !v.is_empty()) else {
                skip("version");
                continue;
            };
            let Some(description) = text("description").cloned() else {
                skip("description");
                continue;
            };
            let already_seen = by_name.contains_key(&name);
            if already_seen && !options.include_shadowed {
                let _ = logger.debug(
                    format!(
                        "Skill \"{name}\" already discovered from higher-precedence tier; \
                         skipping {tier} at {skill_dir}"
                    )
                    .as_str(),
                    None,
                );
                continue;
            }
            let manifest = manifest_from(&front, name.clone(), version, description, true);
            let body = sb_js::trim(&front.content);
            let discovered = DiscoveredSkill {
                manifest,
                tier,
                path: skill_dir,
                body: (!body.is_empty()).then(|| JsString::from(body)),
            };
            if already_seen {
                shadowed.push(discovered);
            } else {
                by_name.insert(name, discovered);
            }
        }
    }

    by_name
        .into_iter()
        .map(|(_, skill)| skill)
        .chain(shadowed)
        .collect()
}

thread_local! {
    /// Busts the module cache.
    static IMPORT_NONCE: Cell<u64> = const { Cell::new(0) };
}

/// Imports the skill's `index.ts`/`index.js`, or for a shipped skill its folder, and returns its
/// tools, each named `skill_{skill}_{tool}`.
pub async fn load_skill_tools(
    loader: LoaderWorld,
    skill: DiscoveredSkill,
) -> Result<Vec<Rc<dyn ITool>>, SkillError> {
    let logger = get_logger_safe();
    let name = skill.manifest.name.clone();
    let shipped = shipped_name(&loader.bundled_dir, &skill.path).is_some();
    let Some(entry_path) = start(resolve_entry_point(skill.path.clone(), shipped)).await? else {
        let _ = logger.warn(
            format!("Skill \"{name}\" has no entry point (index.ts/index.js)").as_str(),
            None,
        );
        return Ok(Vec::new());
    };
    // Code that changed outside any recorded update is named before it runs.
    let drift = start(describe_pin_drift(
        loader.world.clone(),
        skill.path.clone(),
        name.clone(),
    ))
    .await;
    if let Ok(Some(drift)) = drift {
        let _ = logger.warn(drift.as_str(), None);
    }

    let nonce = IMPORT_NONCE.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let module = loader.importer.import(&entry_path, nonce).await?;
    let Some(tools) = module.default.or(module.tools) else {
        let _ = logger.warn(
            format!("Skill \"{name}\" does not export a tools array").as_str(),
            None,
        );
        return Ok(Vec::new());
    };

    let mut seen = std::collections::HashSet::new();
    let mut namespaced = Vec::new();
    for tool in tools {
        let ns_name = format!("skill_{name}_{}", tool.name());
        if !seen.insert(ns_name.clone()) {
            let _ = logger.warn(
                format!(
                    "Skill \"{name}\": duplicate tool name \"{}\" — skipping",
                    tool.name()
                )
                .as_str(),
                None,
            );
            continue;
        }
        if let Some(error) = tool.load_error() {
            return Err(SkillError::Thrown(error.message));
        }
        namespaced.push(namespace_runtime_tool(tool, &ns_name));
    }
    Ok(namespaced)
}

/// The entry point, decided from the directory listing by the trust scan's rule: a name that
/// differs only in case is refused, never resolved through `stat`. A shipped skill is its folder.
async fn resolve_entry_point(
    skill_dir: String,
    shipped: bool,
) -> Result<Option<String>, SkillError> {
    let Ok(entries) = ready(sb_js::dir::read_dir_sorted(&skill_dir)).await else {
        return Ok(None);
    };
    let names: Vec<String> = entries
        .into_iter()
        .filter(|e| !matches!(e.kind, sb_js::dir::Kind::Directory))
        .map(|e| e.name)
        .collect();
    if shipped {
        let found = ready(std::fs::metadata(&skill_dir)).await;
        return Ok(found.is_ok_and(|s| s.is_dir()).then_some(skill_dir));
    }
    let Some(entry) = find_skill_entry_point(&names) else {
        return Ok(None);
    };
    if !entry.exact {
        return Err(SkillError::Refused(format!(
            "Entry point \"{}\" is not named exactly {}; refusing to load it (rename it)",
            entry.name,
            entry_points(" or ")
        )));
    }
    let candidate = path::join(&[&skill_dir, &entry.name]);
    let found = ready(std::fs::metadata(&candidate)).await;
    Ok(found.is_ok_and(|s| s.is_file()).then_some(candidate))
}
