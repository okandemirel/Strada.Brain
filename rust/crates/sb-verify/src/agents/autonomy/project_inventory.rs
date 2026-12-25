//! `agents/autonomy/project-inventory.ts`: what this project already has, measured from the tree
//! itself.

use sb_codeintel::agents::autonomy::csharp_source::is_vendor_path;
use sb_js::JsError;
use sb_js::path::{basename, dirname};

use crate::re::group;
use crate::text::{exists, join, read_utf8, relative, sort_strings};
use crate::unity::project_fs::{Matcher, SceneWiringIo, walk_files_for_inventory};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectInventory {
    /// Module directories with a `ModuleConfig`, by name.
    pub modules: Vec<String>,
    /// `…Service` classes the project declares, by name.
    pub services: Vec<String>,
    /// Scene paths, project-relative, POSIX.
    pub scenes: Vec<String>,
    /// The scenes `EditorBuildSettings` enables, project-relative, POSIX.
    pub shipped_scenes: Vec<String>,
    /// Game .cs files under Assets, vendored code excluded.
    pub script_count: usize,
    /// True when Assets exists at all.
    pub measured: bool,
}

const INVENTORY_BUDGET: usize = 4_000;

fn posix(p: &str) -> String {
    p.replace('\\', "/")
}

struct InventoryIo;

impl SceneWiringIo for InventoryIo {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        walk_files_for_inventory(dir, INVENTORY_BUDGET, matches)
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        read_utf8(path)
    }

    fn exists(&self, path: &str) -> bool {
        exists(path)
    }
}

/// Keeps the first of each, as a `Set` does.
fn add(set: &mut Vec<String>, seen: &mut std::collections::HashSet<String>, item: String) {
    if seen.insert(item.clone()) {
        set.push(item);
    }
}

/// The project's own surface, as files.
pub fn read_project_inventory(
    project_root: &str,
    io: Option<&dyn SceneWiringIo>,
) -> Result<ProjectInventory, JsError> {
    let io = io.unwrap_or(&InventoryIo);
    let assets = join(&[project_root, "Assets"]);
    if !io.exists(&assets) {
        return Ok(ProjectInventory::default());
    }
    let files = io.list_files(
        &assets,
        Some(&|f: &str| f.ends_with(".cs") || f.ends_with(".unity")),
    );
    let mut modules = Vec::new();
    let mut services = Vec::new();
    let mut seen_modules = std::collections::HashSet::new();
    let mut seen_services = std::collections::HashSet::new();
    let mut scenes = Vec::new();
    let mut script_count = 0;
    let config_class = re!(r"\bclass\s+\w+\s*:\s*(?:[\w.]+\.)?\w*ModuleConfig\b", "u");
    let config_name = re!(r"ModuleConfig\b", "u");
    let service = re!(r"\bclass\s+(\w*Service)\b", "gu");
    for file in &files {
        if file.ends_with(".unity") {
            scenes.push(posix(&relative(project_root, file)));
            continue;
        }
        if is_vendor_path(file) {
            continue;
        }
        script_count += 1;
        let Ok(text) = io.read_file(file) else {
            continue;
        };
        if (config_class.test(&text)? || config_name.test(basename(file))?)
            && let Some(module) = module_name_of(project_root, file)?
        {
            add(&mut modules, &mut seen_modules, module);
        }
        for m in service.all(&text)? {
            add(
                &mut services,
                &mut seen_services,
                group(&m, 1).unwrap_or_default(),
            );
        }
    }
    sort_strings(&mut modules);
    sort_strings(&mut services);
    sort_strings(&mut scenes);
    Ok(ProjectInventory {
        modules,
        services,
        scenes,
        shipped_scenes: read_shipped_scenes(project_root, io)?,
        script_count,
        measured: true,
    })
}

/// `Assets/Modules/<Name>/…` → `<Name>`; a config outside a Modules folder names its own
/// directory.
fn module_name_of(project_root: &str, file: &str) -> Result<Option<String>, JsError> {
    let rel = posix(&relative(project_root, file));
    if let Some(name) = re!(r"(?:^|\/)Modules\/([^/]+)\/", "u").group(&rel)? {
        return Ok(Some(name));
    }
    let parent = dirname(file);
    let dir = basename(&parent);
    Ok((!dir.is_empty() && dir != "Assets").then(|| dir.to_owned()))
}

/// The scenes `EditorBuildSettings` marks enabled, in build order.
fn read_shipped_scenes(project_root: &str, io: &dyn SceneWiringIo) -> Result<Vec<String>, JsError> {
    let settings = join(&[project_root, "ProjectSettings", "EditorBuildSettings.asset"]);
    if !io.exists(&settings) {
        return Ok(Vec::new());
    }
    let Ok(text) = io.read_file(&settings) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let entries = re!(r"-\s+enabled:", "u")
        .0
        .with_borrow(|r| r.split(&text))?;
    for entry in entries.into_iter().skip(1).flatten() {
        if !re!(r"^\s*1\b", "u").test(&entry)? {
            continue;
        }
        if let Some(path) = re!(r"\n\s*path:\s*(\S+)", "u").group(&entry)?
            && !path.is_empty()
        {
            out.push(posix(&path));
        }
    }
    Ok(out)
}

/// The inventory as the sentence a planner reads, or `None` when there is nothing to say.
pub fn describe_project_inventory(
    project_root: &str,
    io: Option<&dyn SceneWiringIo>,
) -> Result<Option<String>, JsError> {
    let inv = read_project_inventory(project_root, io)?;
    if !inv.measured || (inv.modules.is_empty() && inv.services.is_empty() && inv.scenes.is_empty())
    {
        return Ok(None);
    }
    let list = |items: &[String]| -> String {
        const CAP: usize = 12;
        if items.is_empty() {
            return "none".to_owned();
        }
        let shown: Vec<&str> = items.iter().take(CAP).map(String::as_str).collect();
        let more = if items.len() > CAP {
            format!(", …and {} more", items.len() - CAP)
        } else {
            String::new()
        };
        shown.join(", ") + &more
    };
    let build = inv.shipped_scenes.first().map_or_else(
        || " (none enabled in the build)".to_owned(),
        |first| format!(" (the build opens {first})"),
    );
    Ok(Some(
        [
            "WHAT THIS PROJECT ALREADY HAS (measured from the tree just now, not claimed):".to_owned(),
            format!("- modules: {}", list(&inv.modules)),
            format!("- services: {}", list(&inv.services)),
            format!("- scenes: {}{build}", list(&inv.scenes)),
            format!("- {} game script(s) under Assets", inv.script_count),
            "Plan against this: a requirement that an existing module, service or scene already covers is planned as a CHANGE to that file, named in the goal. Adding a second module, service or scene for work one of these already does is the defect this note exists to prevent — a measured game carried three parallel simulations because each campaign planned as if the project were empty.".to_owned(),
        ]
        .join("\n"),
    ))
}
