//! The project on disk: the tree as Unity sees it, its packages, its input handling and its
//! assemblies.

use std::collections::{HashMap, HashSet};
use std::fs;

use sb_js::{DepthGuard, JsString, cmp16, json, to_lower_case, trim_units};

use super::{ACCEPTANCE_ASSEMBLY_NAME, ACCEPTANCE_DIR, AcceptanceFilesError};

/// Bounds a scan of a very large project.
const MAX_SCANNED_FILES: usize = 60_000;

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `resolve(projectRoot)`.
pub(crate) fn resolve_root(project_root: &str) -> String {
    sb_js::path::resolve(&[project_root], cwd)
}

/// `join(root, ...rel.split("/"))`.
pub(super) fn abs_of(root: &str, rel: &str) -> String {
    let mut parts = vec![root];
    parts.extend(rel.split('/'));
    sb_js::path::join(&parts)
}

pub(super) fn lstat_of(path: &str) -> Option<fs::Metadata> {
    fs::symlink_metadata(path).ok()
}

/// `readFileSync(path, "utf8")`.
pub(super) fn read_utf8(path: &str) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
}

/// A file of at most `max_bytes`, without its byte-order mark.
pub(super) fn read_text(path: &str, max_bytes: u64) -> Option<String> {
    let stat = fs::metadata(path).ok()?;
    if !stat.is_file() || stat.len() > max_bytes {
        return None;
    }
    let text = read_utf8(path).ok()?;
    Some(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

pub(super) const READ_LIMIT: u64 = 2_000_000;

/// The names in a folder as `readdirSync(dir).sort()` gives them: decoded, in UTF-16 order.
pub(super) fn sorted_names(dir: &str) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort_by(|a, b| cmp16(a, b));
    Ok(names)
}

struct Walk<'a> {
    seen: HashSet<std::path::PathBuf>,
    count: usize,
    visit: &'a mut dyn FnMut(&str, &str) -> Result<(), AcceptanceFilesError>,
}

impl Walk<'_> {
    fn walk(
        &mut self,
        abs: &str,
        rel: &str,
        depth: &mut DepthGuard,
    ) -> Result<(), AcceptanceFilesError> {
        let Ok(real) = sb_log::node_fs::canonicalize(abs) else {
            return Ok(());
        };
        if !self.seen.insert(real) {
            return Ok(());
        }
        let Ok(names) = sorted_names(abs) else {
            return Ok(());
        };
        for name in names {
            if self.count >= MAX_SCANNED_FILES {
                return Ok(());
            }
            if name.starts_with('.') || name.ends_with('~') || name == "node_modules" {
                continue;
            }
            let child_abs = sb_js::path::join(&[abs, &name]);
            let child_rel = format!("{rel}/{name}");
            if inside_acceptance_dir(&child_rel) {
                continue;
            }
            let Ok(stat) = fs::metadata(&child_abs) else {
                continue;
            };
            if stat.is_dir() {
                depth.enter(|deeper| self.walk(&child_abs, &child_rel, deeper))??;
            } else if stat.is_file() {
                self.count += 1;
                (self.visit)(&child_rel, &child_abs)?;
            }
        }
        Ok(())
    }
}

/// Every file under `start_rel` (project-relative, "/"-separated), the way Unity sees the tree:
/// hidden and `~` folders skipped, and the system's own folder.
pub(super) fn walk_project(
    root: &str,
    start_rel: &str,
    visit: &mut dyn FnMut(&str, &str) -> Result<(), AcceptanceFilesError>,
) -> Result<(), AcceptanceFilesError> {
    let mut walk = Walk {
        seen: HashSet::new(),
        count: 0,
        visit,
    };
    walk.walk(
        &abs_of(root, start_rel),
        start_rel,
        &mut DepthGuard::new(4096),
    )
}

fn inside_acceptance_dir(rel: &str) -> bool {
    rel.strip_prefix(ACCEPTANCE_DIR)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Package names the project depends on, directly or through another package.
pub(super) fn project_packages(root: &str) -> HashSet<JsString> {
    let mut names = HashSet::new();
    for file in ["manifest.json", "packages-lock.json"] {
        let path = sb_js::path::join(&[root, "Packages", file]);
        let Some(text) = read_text(&path, READ_LIMIT) else {
            continue;
        };
        // An unreadable manifest names no package; Unity would not open the project either.
        let Ok(parsed) = json::parse(&text) else {
            continue;
        };
        let dependencies = parsed.as_object().and_then(|o| o.get("dependencies"));
        // An array's keys are indices, which no package is named.
        if let Some(dependencies) = dependencies.and_then(json::Value::as_object) {
            names.extend(dependencies.keys().cloned());
        }
    }
    names
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputRoute {
    InputSystem,
    EventSystem,
    None,
}

impl InputRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            InputRoute::InputSystem => "input-system",
            InputRoute::EventSystem => "event-system",
            InputRoute::None => "none",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveInputHandler {
    Old,
    New,
    Both,
}

impl ActiveInputHandler {
    pub fn as_str(self) -> &'static str {
        match self {
            ActiveInputHandler::Old => "old",
            ActiveInputHandler::New => "new",
            ActiveInputHandler::Both => "both",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InputInjection {
    /// How the harness's Tap/Drag/Press reach the game in this project.
    pub route: InputRoute,
    pub input_system_package: bool,
    pub ugui: bool,
    /// ProjectSettings' active input handling; absent when it could not be read.
    pub active_input_handler: Option<ActiveInputHandler>,
    pub detail: &'static str,
}

/// How input can be injected into this project, from `Packages/manifest.json` and
/// ProjectSettings.
pub fn detect_input_injection(project_root: &str) -> Result<InputInjection, AcceptanceFilesError> {
    let root = resolve_root(project_root);
    let packages = project_packages(&root);
    let input_system_package = packages.contains(&JsString::from("com.unity.inputsystem"));
    let ugui = packages.contains(&JsString::from("com.unity.ugui"));
    let path = sb_js::path::join(&[&root, "ProjectSettings", "ProjectSettings.asset"]);
    let mut active_input_handler = None;
    if let Some(settings) = read_text(&path, 20_000_000) {
        let value = re!(r"^\s*activeInputHandler:\s*(\d+)\s*$", "m").group(&settings)?;
        active_input_handler = Some(match value.as_deref() {
            Some("1") => ActiveInputHandler::New,
            Some("2") => ActiveInputHandler::Both,
            _ => ActiveInputHandler::Old,
        });
    }
    let (route, detail) = if input_system_package
        && active_input_handler != Some(ActiveInputHandler::Old)
    {
        (
            InputRoute::InputSystem,
            "Input System device events (a mouse, or the touchscreen when it is the only pointer); gameplay code and the Input System UI module both see them",
        )
    } else if ugui {
        (
            InputRoute::EventSystem,
            if input_system_package {
                "the Input System package is installed but the project's active input handling is the old Input Manager, which a test cannot drive: only EventSystem pointer events, which reach UI and objects a raycaster hits, never code polling UnityEngine.Input"
            } else {
                "the old Input Manager, which a test cannot drive: only EventSystem pointer events, which reach UI and objects a raycaster hits, never code polling UnityEngine.Input"
            },
        )
    } else {
        (
            InputRoute::None,
            "no input can be injected: the project has neither the Input System package with the new input handling enabled nor uGUI's EventSystem",
        )
    };
    Ok(InputInjection {
        route,
        input_system_package,
        ugui,
        active_input_handler,
        detail,
    })
}

const TEST_RUNNER_REFERENCES: [&str; 4] = [
    "UnityEngine.TestRunner",
    "UnityEditor.TestRunner",
    "GUID:27619889b8ba8c24980f49ee34dbb44a",
    "GUID:0acc523941302664db1f4e527237feb3",
];

fn strings_of<'a>(json: &'a json::Object, key: &str) -> Vec<&'a JsString> {
    json.get(key)
        .and_then(json::Value::as_array)
        .map(|items| items.iter().filter_map(json::Value::as_str).collect())
        .unwrap_or_default()
}

fn has(list: &[&JsString], word: &str) -> bool {
    list.iter().any(|s| **s == *word)
}

/// Why an asmdef is not a runtime assembly a PlayMode test may reference.
fn not_runtime_because(
    rel: &str,
    name: &JsString,
    json: &json::Object,
) -> Result<Option<&'static str>, AcceptanceFilesError> {
    let mut folders: Vec<&str> = rel.split('/').collect();
    folders.pop();
    if folders.iter().any(|f| to_lower_case(f) == "editor") {
        return Ok(Some("under an Editor folder"));
    }
    let include = strings_of(json, "includePlatforms");
    if include.len() == 1 && has(&include, "Editor") {
        return Ok(Some("editor-only"));
    }
    if (!include.is_empty() && !has(&include, "Editor"))
        || has(&strings_of(json, "excludePlatforms"), "Editor")
    {
        return Ok(Some("not built for the editor"));
    }
    if has(
        &strings_of(json, "defineConstraints"),
        "UNITY_INCLUDE_TESTS",
    ) {
        return Ok(Some("a test assembly (UNITY_INCLUDE_TESTS)"));
    }
    if strings_of(json, "references")
        .iter()
        .any(|r| TEST_RUNNER_REFERENCES.iter().any(|t| **r == **t))
    {
        return Ok(Some("a test assembly (references the test runner)"));
    }
    // Only ASCII spellings lower to this name, so a lossy reading decides the same.
    if strings_of(json, "precompiledReferences")
        .iter()
        .any(|p| to_lower_case(&p.to_string_lossy()) == "nunit.framework.dll")
    {
        return Ok(Some("a test assembly (references NUnit)"));
    }
    if has(
        &strings_of(json, "optionalUnityReferences"),
        "TestAssemblies",
    ) {
        return Ok(Some("a test assembly"));
    }
    for folder in &folders {
        if re!(r"^tests?$", "i").test(folder)? {
            return Ok(Some("under a Tests folder"));
        }
    }
    for part in name.units().split(|&u| u == u16::from(b'.')) {
        if re!(r"^(?:tests?|editor)$", "i").test_u(part)? {
            return Ok(Some("named as a test or editor assembly"));
        }
    }
    Ok(None)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssemblyRef {
    pub name: JsString,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExcludedAssembly {
    pub name: JsString,
    pub path: String,
    pub why: &'static str,
}

pub(super) struct Owner {
    pub game: bool,
}

pub(super) struct AssemblyScan {
    /// The game's runtime assemblies: what a check observes.
    pub runtime: Vec<AssemblyRef>,
    pub excluded: Vec<ExcludedAssembly>,
    /// Folder to the assembly its scripts compile into.
    pub owners: HashMap<String, Owner>,
    /// Strada.Core's own asmdef is under Assets (a vendored copy rather than a package).
    pub framework_in_assets: bool,
}

pub(super) fn scan_assemblies(root: &str) -> Result<AssemblyScan, AcceptanceFilesError> {
    let mut runtime: Vec<AssemblyRef> = Vec::new();
    let mut excluded = Vec::new();
    let mut owners = HashMap::new();
    let mut refs: Vec<(String, JsString)> = Vec::new();
    let mut framework_in_assets = false;
    walk_project(root, "Assets", &mut |rel, abs| {
        let is_asmdef = rel.ends_with(".asmdef");
        if !is_asmdef && !rel.ends_with(".asmref") {
            return Ok(());
        }
        let dir = rel.rsplit_once('/').map_or(rel, |(dir, _)| dir).to_owned();
        let left_out = |why| ExcludedAssembly {
            name: rel.into(),
            path: rel.to_owned(),
            why,
        };
        let text = read_text(abs, READ_LIMIT).unwrap_or_default();
        let Ok(parsed) = json::parse(&text) else {
            excluded.push(left_out("unreadable JSON"));
            return Ok(());
        };
        if matches!(parsed, json::Value::Null) {
            let key = if is_asmdef { "name" } else { "reference" };
            return Err(AcceptanceFilesError::Refused(format!(
                "Cannot read properties of null (reading '{key}')"
            )));
        }
        // Any other value that is no object has none of these members.
        let empty = json::Object::new();
        let fields = parsed.as_object().unwrap_or(&empty);
        if !is_asmdef {
            let reference = fields.get("reference").and_then(json::Value::as_str);
            refs.push((dir, reference.cloned().unwrap_or_default()));
            return Ok(());
        }
        let name = fields.get("name").and_then(json::Value::as_str);
        let name = name.map_or_else(JsString::new, |n| {
            JsString::from_units(trim_units(n.units()).to_vec())
        });
        if name.is_empty() {
            excluded.push(left_out("no assembly name"));
            return Ok(());
        }
        let why = not_runtime_because(rel, &name, fields)?;
        // The framework is referenced by name; it is not the game.
        let framework = re!(r"^Strada\.Core(?:\.|$)", "").test_u(name.units())?;
        if name == *"Strada.Core" {
            framework_in_assets = true;
        }
        if let Some(why) = why {
            excluded.push(ExcludedAssembly {
                name,
                path: rel.to_owned(),
                why,
            });
        } else if !framework && name != *ACCEPTANCE_ASSEMBLY_NAME {
            runtime.push(AssemblyRef {
                name,
                path: rel.to_owned(),
            });
        }
        owners.insert(
            dir,
            Owner {
                game: why.is_none() && !framework,
            },
        );
        Ok(())
    })?;
    let names: HashSet<&JsString> = runtime.iter().map(|a| &a.name).collect();
    for (dir, reference) in refs {
        owners.insert(
            dir,
            Owner {
                game: names.contains(&reference),
            },
        );
    }
    runtime.sort_by(|a, b| a.name.units().cmp(b.name.units()));
    runtime.dedup_by(|a, b| a.name == b.name);
    Ok(AssemblyScan {
        runtime,
        excluded,
        owners,
        framework_in_assets,
    })
}
