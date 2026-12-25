//! `agents/autonomy/verifier-pipeline-project-checks.ts`: could `shell_exec` check anything in
//! this project?

use std::collections::{HashSet, VecDeque};
use std::io;

use sb_codeintel::agents::dotnet_project_presence::has_dotnet_project_file;
use sb_js::dir::{DirEntry, Kind, read_dir_sorted};
use sb_js::json::{self, Object, Value};
use sb_values::agents::multi::workspace_lease_sidecar_files::LEASE_SIDECAR_FILES;

use crate::text::{exists, join, read_utf8, sort_strings};

/// Where the scan stops: entries seen in all, and levels below the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanLimits {
    pub entries: usize,
    pub depth: usize,
}

pub const SCAN_LIMITS: ScanLimits = ScanLimits {
    entries: 20_000,
    depth: 12,
};

/// Version-control stores: never entered.
pub const SKIPPED_DIRS: &[&str] = &[".git", ".hg", ".svn"];
/// Strada.Brain's own store in a project root: not entered at the root only.
pub const BRAIN_STORE_DIR: &str = ".strada";

/// What the record says is never read.
pub const NOT_ENTERED: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".strada/ at the root",
    ".strada-lease-owner.json at the root",
    ".strada-lease-seed.json at the root",
];

/// Why something the scan met was not read.
pub fn not_entered_as(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or("");
    if SKIPPED_DIRS.contains(&name) {
        "version control"
    } else if LEASE_SIDECAR_FILES.contains(&name) {
        "lease bookkeeping"
    } else {
        "brain store"
    }
}

/// Extensions of documents and images.
const INERT_EXTENSIONS: &[&str] = &[
    ".md",
    ".markdown",
    ".txt",
    ".png",
    ".jpg",
    ".jpeg",
    ".gif",
    ".webp",
    ".bmp",
    ".ico",
    ".tif",
    ".tiff",
];
/// Whole names that carry no check.
const INERT_NAMES: &[&str] = &[
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    ".gitignore",
    ".gitattributes",
    ".gitkeep",
    ".keep",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
];
/// The closed set of kinds that carry no check.
pub fn inert_kinds() -> Vec<&'static str> {
    [INERT_EXTENSIONS, INERT_NAMES].concat()
}
/// How many files of another kind the record names.
pub const NAMED_AT_MOST: usize = 5;

/// The kind a file is of when it carries no check.
pub fn inert_kind(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let (name, folders) = segments
        .split_last()
        .map_or(("", &[][..]), |(name, folders)| (*name, folders));
    let tool_input = re!(
        r"^test|(?:^|[^a-z0-9])(?:tests?|specs?)(?:[^a-z0-9]|$)|requirements|constraints|^cmakelists\.txt$",
        "iu"
    );
    let input_dir = re!(r"^requirements$", "iu");
    if tool_input.test(name).unwrap_or(false)
        || folders.iter().any(|d| input_dir.test(d).unwrap_or(false))
    {
        return None;
    }
    if INERT_NAMES.contains(&name) {
        return Some(name.to_owned());
    }
    let extension = sb_js::to_lower_case(sb_js::path::extname(name));
    INERT_EXTENSIONS
        .contains(&extension.as_str())
        .then_some(extension)
}

/// Files whose presence alone means the project has a way to build or test.
const CHECK_MANIFESTS: &[&str] = &[
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "pytest.ini",
    "tox.ini",
    "noxfile.py",
    "Cargo.toml",
    "go.mod",
    "build.gradle",
    "build.gradle.kts",
    "pom.xml",
    "CMakeLists.txt",
    "meson.build",
    "deno.json",
    "deno.jsonc",
    "composer.json",
    "Gemfile",
    "Rakefile",
    "mix.exs",
    "justfile",
    "Justfile",
    "Taskfile.yml",
    "ProjectSettings/ProjectVersion.txt",
    "tsconfig.json",
    "jsconfig.json",
    "conftest.py",
];
/// Directories a test runner collects from by default.
const TEST_DIRS: &[&str] = &["test", "tests", "__tests__", "spec"];
/// Packages that run a check when installed.
const CHECK_PACKAGES: &[&str] = &[
    "typescript",
    "vitest",
    "jest",
    "mocha",
    "ava",
    "tap",
    "jasmine",
    "karma",
    "uvu",
    "@playwright/test",
    "playwright",
    "cypress",
    "eslint",
    "@biomejs/biome",
    "vite",
    "webpack",
    "esbuild",
    "rollup",
    "parcel",
    "tsup",
];
const MAKEFILES: &[&str] = &["Makefile", "makefile", "GNUmakefile"];

fn is_check_name(name: &str) -> bool {
    re!(
        r"^(?:test|tests|check|build|lint|typecheck|verify|compile)(?:$|[:_-])",
        "u"
    )
    .test(name)
    .unwrap_or(false)
}

/// What the project tree holds that `shell_exec` could check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectCheckRecord {
    pub root: String,
    pub directories_read: usize,
    pub files_read: usize,
    pub limits: ScanLimits,
    pub not_entered: Vec<String>,
    /// Set when the scan did not cover the tree.
    pub incomplete: Option<String>,
    pub found: Vec<String>,
    pub kinds_seen: Vec<String>,
    pub other_files: Vec<String>,
    pub other_writes: Vec<String>,
}

fn count(n: usize) -> Value {
    Value::from(n as f64)
}

fn strings<S: AsRef<str>>(items: &[S]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.as_ref())).collect())
}

impl ProjectCheckRecord {
    /// The record as the original's object, its members in the same order.
    pub fn to_value(&self) -> Value {
        let mut limits = Object::new();
        limits.insert("entries", count(self.limits.entries));
        limits.insert("depth", count(self.limits.depth));
        let mut o = Object::new();
        o.insert("source", Value::from("project tree"));
        o.insert("root", Value::from(self.root.as_str()));
        o.insert("directoriesRead", count(self.directories_read));
        o.insert("filesRead", count(self.files_read));
        o.insert("limits", Value::Object(limits));
        o.insert("skipped", strings(NOT_ENTERED));
        o.insert("notEntered", strings(&self.not_entered));
        o.insert("looked", strings(&looked()));
        o.insert("inertKinds", strings(&inert_kinds()));
        o.insert("kindsSeen", strings(&self.kinds_seen));
        o.insert("otherFiles", strings(&self.other_files));
        o.insert("otherWrites", strings(&self.other_writes));
        if let Some(incomplete) = &self.incomplete {
            o.insert("incomplete", Value::from(incomplete.as_str()));
        }
        o.insert("found", strings(&self.found));
        Value::Object(o)
    }
}

/// Every manifest kind looked for in each directory, in order.
pub fn looked() -> Vec<String> {
    let mut looked = vec!["package.json (test/build/check/lint scripts)".to_owned()];
    looked.extend(
        MAKEFILES
            .iter()
            .map(|m| format!("{m} (test/build/check targets)")),
    );
    looked.push("*.sln / *.csproj".to_owned());
    looked.extend(CHECK_MANIFESTS.iter().map(|m| (*m).to_owned()));
    looked.push(format!(
        "package.json dependencies ({})",
        CHECK_PACKAGES.join(", ")
    ));
    looked.extend(TEST_DIRS.iter().map(|d| format!("{d}/")));
    looked.push("test files (test_*.py, *_test.py, *_test.go, *.test.*, *.spec.*)".to_owned());
    looked
}

/// `Object.entries(value)` of anything `typeof` calls an object.
fn members(value: Option<&Value>) -> Vec<(String, Value)> {
    match value {
        Some(Value::Object(o)) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn package_json_checks(dir: &str, present: &dyn Fn(&str) -> bool) -> Vec<String> {
    if !present("package.json") {
        return Vec::new();
    }
    let parsed = read_utf8(&join(&[dir, "package.json"]))
        .ok()
        .and_then(|text| json::parse(&text).ok());
    let Some(parsed) = parsed else {
        return vec!["package.json (unreadable)".to_owned()];
    };
    let mut checks = Vec::new();
    for (name, command) in members(parsed.get("scripts")) {
        let runs = command.as_str().is_some_and(|c| {
            !re!(r"no test specified", "u")
                .test(&c.to_string_lossy())
                .unwrap_or(false)
        });
        if is_check_name(&name) && runs {
            checks.push(format!("package.json scripts.{name}"));
        }
    }
    for field in ["dependencies", "devDependencies"] {
        for (name, _) in members(parsed.get(field)) {
            if CHECK_PACKAGES.contains(&name.as_str()) {
                checks.push(format!("package.json {field}.{name}"));
            }
        }
    }
    checks
}

fn makefile_checks(dir: &str, present: &dyn Fn(&str) -> bool) -> Vec<String> {
    let target = re!(r"^([A-Za-z][\w-]*)\s*:(?!=)", "gmu");
    let mut checks = Vec::new();
    for name in MAKEFILES {
        if !present(name) {
            continue;
        }
        let targets = read_utf8(&join(&[dir, name]))
            .ok()
            .and_then(|text| target.all(&text).ok());
        match targets {
            Some(targets) => checks.extend(
                targets
                    .iter()
                    .filter_map(|m| crate::re::group(m, 1))
                    .filter(|t| is_check_name(t))
                    .map(|t| format!("{name} {t}:")),
            ),
            None => checks.push(format!("{name} (unreadable)")),
        }
    }
    checks
}

fn is_directory(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

/// What one directory declares.
fn directory_checks(dir: &str, names: &[String]) -> Vec<String> {
    let set: HashSet<&str> = names.iter().map(String::as_str).collect();
    // The listing's own names, not `exists`: a file system that folds case would read one file
    // as two.
    let present = |name: &str| match name.split_once('/') {
        None => set.contains(name),
        Some((first, _)) => set.contains(first) && exists(&join(&[dir, name])),
    };
    let mut checks = package_json_checks(dir, &present);
    checks.extend(makefile_checks(dir, &present));
    if has_dotnet_project_file(dir) {
        checks.push("*.sln / *.csproj".to_owned());
    }
    checks.extend(
        CHECK_MANIFESTS
            .iter()
            .filter(|m| present(m))
            .map(|m| (*m).to_owned()),
    );
    checks.extend(
        TEST_DIRS
            .iter()
            .filter(|d| set.contains(*d) && is_directory(&join(&[dir, d])))
            .map(|d| format!("{d}/")),
    );
    let test_file = re!(
        r"^(?:test_[\w-]+\.py|[\w-]+_test\.(?:py|go)|[\w.-]+\.(?:test|spec)\.[cm]?[jt]sx?)$",
        "u"
    );
    let mut tests: Vec<String> = set
        .iter()
        .filter(|name| test_file.test(name).unwrap_or(false))
        .map(|name| (*name).to_owned())
        .collect();
    sort_strings(&mut tests);
    checks.extend(tests);
    checks
}

/// How the scan reads a directory; a test may stand in for the disk.
pub type ReadDirectory<'a> = &'a dyn Fn(&str) -> io::Result<Vec<DirEntry>>;

/// The code of a read error, or "an error" where it has none.
fn code_of(error: &io::Error) -> String {
    if error.raw_os_error().is_none() {
        return "an error".to_owned();
    }
    let reason = sb_log::node_fs::reason(error);
    reason.split(':').next().unwrap_or_default().to_owned()
}

/// `None` when the root cannot be read. Otherwise the record of a breadth-first scan of the
/// tree. `writes` are the paths this run's writers wrote.
pub fn measure_project_checks(
    root: &str,
    limits: Option<ScanLimits>,
    read_directory: Option<ReadDirectory<'_>>,
    writes: &[String],
) -> Option<ProjectCheckRecord> {
    let limits = limits.unwrap_or(SCAN_LIMITS);
    let mut queue = VecDeque::from([(root.to_owned(), String::new(), 0_usize)]);
    let mut entries_seen = 0;
    let mut not_entered = Vec::new();
    let mut kinds_seen = HashSet::new();
    let mut seen_writes = HashSet::new();
    let mut record = ProjectCheckRecord {
        root: root.to_owned(),
        directories_read: 0,
        files_read: 0,
        limits,
        not_entered: Vec::new(),
        incomplete: None,
        found: Vec::new(),
        kinds_seen: Vec::new(),
        other_files: Vec::new(),
        other_writes: writes
            .iter()
            .filter(|path| seen_writes.insert((*path).clone()) && inert_kind(path).is_none())
            .cloned()
            .collect(),
    };
    'scan: while let Some((dir, rel, depth)) = queue.pop_front() {
        let entries = match read_directory {
            Some(read) => read(&dir),
            None => read_dir_sorted(&dir),
        };
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) => {
                if rel.is_empty() {
                    return None;
                }
                record.incomplete = Some(format!("{rel}/ could not be read ({})", code_of(&error)));
                break;
            }
        };
        record.directories_read += 1;
        entries_seen += entries.len();
        if entries_seen > limits.entries {
            record.incomplete = Some(format!(
                "the tree holds more than {} entries",
                limits.entries
            ));
            break;
        }
        let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        let found = directory_checks(&dir, &names);
        if !found.is_empty() {
            record.found = found
                .into_iter()
                .map(|label| {
                    if rel.is_empty() {
                        label
                    } else {
                        format!("{rel}/{label}")
                    }
                })
                .collect();
            break;
        }
        for entry in entries {
            let path = join(&[&dir, &entry.name]);
            let child = if rel.is_empty() {
                entry.name.clone()
            } else {
                format!("{rel}/{}", entry.name)
            };
            let at_root = rel.is_empty();
            let name = entry.name.as_str();
            if SKIPPED_DIRS.contains(&name)
                || (at_root && name == BRAIN_STORE_DIR && entry.kind == Kind::Directory)
                || (at_root && LEASE_SIDECAR_FILES.contains(&name) && entry.kind == Kind::File)
            {
                not_entered.push(child);
                continue;
            }
            if entry.kind == Kind::Symlink && is_directory(&path) {
                record.incomplete = Some(format!("{child}/ is a linked directory, not followed"));
                break 'scan;
            }
            if entry.kind == Kind::Directory {
                if depth + 1 > limits.depth {
                    record.incomplete =
                        Some(format!("{child}/ is deeper than {} levels", limits.depth));
                    break 'scan;
                }
                queue.push_back((path, child, depth + 1));
                continue;
            }
            record.files_read += 1;
            match inert_kind(&child) {
                Some(kind) => {
                    kinds_seen.insert(kind);
                }
                None if record.other_files.len() < NAMED_AT_MOST => record.other_files.push(child),
                None => {}
            }
        }
    }
    sort_strings(&mut not_entered);
    record.not_entered = not_entered;
    let mut kinds: Vec<String> = kinds_seen.into_iter().collect();
    sort_strings(&mut kinds);
    record.kinds_seen = kinds;
    Some(record)
}
