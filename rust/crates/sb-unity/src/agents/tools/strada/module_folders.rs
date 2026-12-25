//! `module-folders.ts`: what a module's folders are is declared by the installed Strada.Core.

use sb_config::config::package_checkout::{SUBMODULE_INIT_COMMAND, is_incomplete_checkout};
use sb_js::{JsError, Regex, path};

/// Where the installed framework lives.
pub const CORE_INSTALL_PATH: &str = "Packages/Submodules/Strada.Core";

/// The files inside it that may declare the layout, newest home first.
pub const LAYOUT_DECLARATION_FILES: [&str; 2] = [
    "Editor/ModuleGenerator/Config/ModuleLayout.cs",
    "Editor/ModuleGenerator/Config/DirectoryStructureConfig.cs",
];

/// One folder entry of Strada.Core's module layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredFolder {
    /// Module-relative path, such as `Scripts/Services`.
    pub path: String,
    /// Created for every module.
    pub mandatory: bool,
    /// Created only when asked for.
    pub optional: bool,
    /// The `ComponentType` name that turns this folder on.
    pub component: Option<String>,
}

/// `ComponentType` to the one whose folder its files go into, in insertion order; `None` is the
/// module's code root.
pub type FolderOwners = Vec<(String, Option<String>)>;

/// The layout an installed Strada.Core declares, and the file it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredLayout {
    pub file: String,
    pub folders: Vec<DeclaredFolder>,
    pub folder_owners: FolderOwners,
}

/// What reading the layout found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutLookup {
    Declared(DeclaredLayout),
    NotInstalled,
    /// A framework directory with no `package.json`: a checkout that never happened.
    Incomplete,
    /// A framework that is there but whose layout this reader cannot follow.
    Unreadable(String),
}

/// File access, so a notice can be tested without a project on disk.
pub trait LayoutFs {
    fn exists(&self, path: &str) -> bool;
    /// The text, or `None` where reading throws.
    fn read(&self, path: &str) -> Option<String>;
}

/// `existsSync` and `readFileSync(path, "utf-8")`.
pub struct NodeFs;

impl LayoutFs for NodeFs {
    fn exists(&self, path: &str) -> bool {
        std::fs::metadata(path).is_ok()
    }

    fn read(&self, path: &str) -> Option<String> {
        let bytes = std::fs::read(path).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

const ENTRY_RE: &str = r"new\s+FolderEntry\s*\{([^}]*)\}";
const PATH_RE: &str = r#"Path\s*=\s*"([^"]+)""#;
const MANDATORY_RE: &str = r"IsMandatory\s*=\s*true";
const OPTIONAL_RE: &str = r"IsOptional\s*=\s*true";
const COMPONENT_RE: &str = r"RequiredComponent\s*=\s*ComponentType\.(\w+)";
const OWNER_METHOD_RE: &str = r"\bFolderOwner\s*\(\s*ComponentType\s+\w+\s*\)";
const STATEMENT_ARM_RE: &str = r"((?:case\s+[^:;{}]+:\s*)+)return\s+ComponentType\.(\w+)\s*;";
const EXPRESSION_ARM_RE: &str = r"((?:ComponentType\.\w+\s*(?:or\s+)?)+)=>\s*ComponentType\.(\w+)";
const CASE_RE: &str = r"ComponentType\.(\w+)";

fn group(groups: &[Option<String>], i: usize) -> Option<&str> {
    groups.get(i).and_then(|g| g.as_deref())
}

/// The folder list of a declaration source.
///
/// # Errors
///
/// An expression that runs out of V8's backtracking stack.
pub fn parse_declared_folders(source: &str) -> Result<Vec<DeclaredFolder>, JsError> {
    let mut path_re = Regex::new(PATH_RE, "")?;
    let mut component_re = Regex::new(COMPONENT_RE, "")?;
    let mut mandatory_re = Regex::new(MANDATORY_RE, "")?;
    let mut optional_re = Regex::new(OPTIONAL_RE, "")?;
    let mut folders = Vec::new();
    for found in Regex::new(ENTRY_RE, "g")?.match_all(source)? {
        let body = group(&found.groups, 1).unwrap_or_default();
        let Some(path) = path_re
            .exec(body)?
            .and_then(|m| group(&m.groups, 1).map(str::to_owned))
        else {
            continue;
        };
        let component = component_re
            .exec(body)?
            .and_then(|m| group(&m.groups, 1).map(str::to_owned));
        folders.push(DeclaredFolder {
            path,
            mandatory: mandatory_re.test(body)?,
            optional: optional_re.test(body)?,
            // ComponentType.None is the enum's "not set" member, not a component.
            component: component.filter(|c| c != "None"),
        });
    }
    Ok(folders)
}

/// The body of the method whose signature ends at the start of `rest`: up to its closing brace
/// or `;`.
fn method_body(rest: &str) -> &str {
    let mut depth = 0_i64;
    for (i, ch) in rest.char_indices() {
        let end = match ch {
            '{' => {
                depth += 1;
                false
            }
            '}' => {
                depth -= 1;
                depth == 0
            }
            ';' => depth == 0,
            _ => false,
        };
        if end {
            return rest.get(..=i).unwrap_or(rest);
        }
    }
    rest
}

/// Which components file into another's folder; empty when none is declared.
///
/// # Errors
///
/// An expression that runs out of V8's backtracking stack.
pub fn parse_folder_owners(source: &str) -> Result<FolderOwners, JsError> {
    let mut owners = FolderOwners::new();
    let mut signature = Regex::new(OWNER_METHOD_RE, "")?;
    let Some(start) = signature.exec(source)? else {
        return Ok(owners);
    };
    // The match is ASCII or whole characters, so its end is a unit offset of the text.
    let units: Vec<u16> = source.encode_utf16().collect();
    let length = start.groups.first().and_then(|g| g.as_deref());
    let from = start.index + length.map_or(0, sb_js::len16);
    let rest = String::from_utf16_lossy(units.get(from..).unwrap_or_default());
    let body = method_body(&rest);
    let mut arms = Regex::new(STATEMENT_ARM_RE, "g")?.match_all(body)?;
    arms.extend(Regex::new(EXPRESSION_ARM_RE, "g")?.match_all(body)?);
    let cases = Regex::new(CASE_RE, "g")?;
    for arm in arms {
        let owner = group(&arm.groups, 2)
            .filter(|o| *o != "None")
            .map(str::to_owned);
        for case in cases.match_all(group(&arm.groups, 1).unwrap_or_default())? {
            let Some(component) = group(&case.groups, 1) else {
                continue;
            };
            if Some(component) == owner.as_deref() {
                continue;
            }
            match owners.iter_mut().find(|(c, _)| c == component) {
                Some(entry) => entry.1.clone_from(&owner),
                None => owners.push((component.to_owned(), owner.clone())),
            }
        }
    }
    Ok(owners)
}

/// The layout a Strada.Core checkout rooted at `core_root` declares.
///
/// # Errors
///
/// An expression that runs out of V8's backtracking stack.
pub fn read_layout_at(core_root: &str, fs: &dyn LayoutFs) -> Result<LayoutLookup, JsError> {
    if !fs.exists(core_root) {
        return Ok(LayoutLookup::NotInstalled);
    }
    let mut problems = Vec::new();
    for relative in LAYOUT_DECLARATION_FILES {
        let file = path::join(&[core_root, relative]);
        if !fs.exists(&file) {
            problems.push(format!("{relative}: not found"));
            continue;
        }
        let Some(source) = fs.read(&file) else {
            problems.push(format!("{relative}: could not be read"));
            continue;
        };
        let folders = parse_declared_folders(&source)?;
        if folders.is_empty() {
            problems.push(format!("{relative}: lists no folder entries"));
            continue;
        }
        let folder_owners = parse_folder_owners(&source)?;
        return Ok(LayoutLookup::Declared(DeclaredLayout {
            file,
            folders,
            folder_owners,
        }));
    }
    if is_incomplete_checkout(core_root, |p| fs.exists(p)) {
        return Ok(LayoutLookup::Incomplete);
    }
    Ok(LayoutLookup::Unreadable(problems.join("; ")))
}

/// What to do about a framework directory whose checkout never finished.
#[must_use]
pub fn incomplete_checkout_hint() -> String {
    let files = LAYOUT_DECLARATION_FILES.map(path::basename).join(", ");
    format!(
        "it holds no package.json and no readable module layout ({files}), as with a submodule \
         that was never checked out — run `{SUBMODULE_INIT_COMMAND}` in the project"
    )
}

/// The layout the Strada.Core installed in this project declares.
///
/// # Errors
///
/// As [`read_layout_at`].
pub fn read_module_layout(project_path: &str, fs: &dyn LayoutFs) -> Result<LayoutLookup, JsError> {
    read_layout_at(&path::join(&[project_path, CORE_INSTALL_PATH]), fs)
}

/// The folder a component's files go into: its own, or the one its owner declares.
#[must_use]
pub fn folder_for_component<'a>(
    folders: &'a [DeclaredFolder],
    folder_owners: &FolderOwners,
    component: &str,
) -> Option<&'a str> {
    let owner = match folder_owners.iter().find(|(c, _)| c == component) {
        Some((_, owner)) => owner.as_deref(),
        None => Some(component),
    };
    let entry = match owner {
        None => folders.iter().find(|f| f.mandatory),
        Some(owner) => folders
            .iter()
            .find(|f| f.component.as_deref() == Some(owner)),
    };
    entry.map(|f| f.path.as_str())
}

fn without_trailing_slashes(folder: &str) -> &str {
    folder.trim_end_matches('/')
}

/// The folders a module gets, given which components it was asked for.
#[must_use]
pub fn folders_for_module(
    declared: &[DeclaredFolder],
    selected_components: &[&str],
    optional_folders: &[String],
    folder_owners: &FolderOwners,
) -> Vec<String> {
    let wanted: Vec<&str> = optional_folders
        .iter()
        .map(|f| without_trailing_slashes(f))
        .collect();
    // Naming a parent ("Art") selects everything declared beneath it.
    let is_wanted = |path: &str| {
        wanted.iter().any(|w| {
            path == *w
                || path
                    .strip_prefix(w)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    let needed: Vec<&str> = selected_components
        .iter()
        .filter_map(
            |component| match folder_owners.iter().find(|(c, _)| c == component) {
                Some((_, owner)) => owner.as_deref(),
                None => Some(*component),
            },
        )
        .filter(|owner| !owner.is_empty())
        .collect();
    declared
        .iter()
        .filter(|folder| {
            folder.mandatory
                || match &folder.component {
                    Some(component) => needed.contains(&component.as_str()),
                    None => folder.optional && is_wanted(&folder.path),
                }
        })
        .map(|folder| folder.path.clone())
        .collect()
}

/// Declared optional folders, for telling an author what they may ask for.
#[must_use]
pub fn optional_folder_paths(declared: &[DeclaredFolder]) -> Vec<String> {
    declared
        .iter()
        .filter(|f| f.optional && f.component.is_none())
        .map(|f| f.path.clone())
        .collect()
}

/// One line of framework presence for startup notices; `None` with no Unity project.
///
/// # Errors
///
/// As [`read_layout_at`].
pub fn describe_framework_install(
    project_path: Option<&str>,
    fs: &dyn LayoutFs,
) -> Result<Option<String>, JsError> {
    let Some(project_path) = project_path.filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    let at = CORE_INSTALL_PATH;
    Ok(Some(match read_module_layout(project_path, fs)? {
        LayoutLookup::Declared(_) => format!(
            "Strada.Core framework detected at {at} — this is a Strada project: build game code \
             as Strada modules with the strada_create_* tools, and read the framework's Runtime/ \
             sources before writing anything a framework subsystem already provides."
        ),
        // Only module creation is blocked by an unreadable layout.
        LayoutLookup::Unreadable(reason) => format!(
            "Strada.Core is installed at {at} — this is a Strada project: build game code as \
             Strada modules, and read the framework's Runtime/ sources before writing anything a \
             framework subsystem already provides. Its module layout could not be read ({reason}), \
             so strada_create_module will refuse until it can be."
        ),
        LayoutLookup::Incomplete => format!(
            "Strada.Core directory present at {at}, but the framework checkout is incomplete: \
             {}. Even so, this is a Strada project: complete the checkout before building game \
             code, since the game is built on the framework and strada_create_module refuses \
             until then.",
            incomplete_checkout_hint()
        ),
        LayoutLookup::NotInstalled => format!(
            "No Strada.Core at {at} — strada_create_module and friends will refuse until the \
             framework is installed there."
        ),
    }))
}
