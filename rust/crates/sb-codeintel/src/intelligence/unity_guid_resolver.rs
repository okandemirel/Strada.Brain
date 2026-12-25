//! `intelligence/unity-guid-resolver.ts`: the GUID of a `.meta` file and who refers to it, asked
//! before a file is deleted.

use std::collections::HashSet;
use std::fs;
use std::future::{Future, Ready, ready};
use std::io;
use std::pin::Pin;

use sb_js::jsre::RegExp;
use sb_js::{JsError, path, to_lower_case};
use sb_log::logger::{Meta, get_logger_safe};
use sb_log::node_fs;

use crate::agents::tools::unity::meta_file_utils::{UNITY_EXCLUDED_DIRS, cwd};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuidReference {
    /// The file that holds the reference.
    pub file_path: String,
    pub line_number: usize,
    pub guid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafetyCheckResult {
    /// No reference was found in the scanned roots.
    pub safe: bool,
    pub guid: Option<String>,
    pub references: Vec<GuidReference>,
    pub warning: Option<String>,
    /// The roots the walk covered.
    pub scanned_roots: Vec<String>,
    /// The extensions the walk read under them; empty when no scan ran.
    pub scanned_file_types: Vec<String>,
    /// Why the walk stopped early. The verdict is then unverified.
    pub scan_incomplete: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuidScanResult {
    pub references: Vec<GuidReference>,
    /// The roots that existed and were walked.
    pub scanned_roots: Vec<String>,
    /// Where the walk stopped early, one line each.
    pub incomplete: Vec<String>,
}

/// The deepest directory level under a scan root the walk enters.
pub const GUID_SCAN_MAX_DEPTH: usize = 25;

/// The default most references a scan gathers.
pub const GUID_SCAN_MAX_RESULTS: usize = 100;

/// The roots that can hold GUID references to an asset.
pub const GUID_SCAN_ROOTS: [&str; 3] = ["Assets", "ProjectSettings", "Packages"];

/// The set, sorted as `[...set].sort()` gives it: ASCII, so bytes order it.
const SEARCHABLE_EXTENSIONS: [&str; 38] = [
    ".anim",
    ".asmdef",
    ".asmref",
    ".asset",
    ".brush",
    ".controller",
    ".cubemap",
    ".flare",
    ".fontsettings",
    ".giparams",
    ".guiskin",
    ".lighting",
    ".mask",
    ".mat",
    ".meta",
    ".mixer",
    ".overridecontroller",
    ".physicmaterial",
    ".physicsmaterial2d",
    ".playable",
    ".prefab",
    ".preset",
    ".rendertexture",
    ".scenetemplate",
    ".shadergraph",
    ".shadersubgraph",
    ".shadervariants",
    ".signal",
    ".spriteatlas",
    ".spriteatlasv2",
    ".terrainlayer",
    ".tss",
    ".unity",
    ".uss",
    ".uxml",
    ".vfx",
    ".vfxblock",
    ".vfxoperator",
];

/// The file types a reference scan reads, sorted.
pub fn guid_scan_file_types() -> Vec<String> {
    SEARCHABLE_EXTENSIONS.map(str::to_owned).to_vec()
}

fn searchable(name: &str) -> bool {
    let ext = to_lower_case(path::extname(name));
    SEARCHABLE_EXTENSIONS.contains(&ext.as_str())
}

/// The code of a Node system error: `error.code ?? "error"`.
fn code(error: &io::Error) -> String {
    let reason = node_fs::reason(error);
    reason.split(':').next().unwrap_or("error").to_owned()
}

/// `await readFile(file, "utf-8")`. The `fs/promises` calls are ready at once until `sb_rt` can
/// run them off the spine.
fn read_file(file: &str) -> Ready<io::Result<String>> {
    ready(fs::read(file).map(|b| String::from_utf8_lossy(&b).into_owned()))
}

fn real_path(of: &str) -> Ready<io::Result<String>> {
    ready(fs::canonicalize(of).map(|p| p.to_string_lossy().into_owned()))
}

fn stat(of: &str) -> Ready<io::Result<fs::Metadata>> {
    ready(fs::metadata(of))
}

fn read_dir(of: &str) -> Ready<io::Result<Vec<sb_js::dir::DirEntry>>> {
    ready(sb_js::dir::read_dir_sorted(of))
}

/// The GUID of a `.meta` file.
///
/// # Errors
///
/// None: what cannot be read or searched has no GUID.
pub async fn extract_guid(meta_file_path: &str) -> Option<String> {
    let content = read_file(meta_file_path).await.ok()?;
    let units: Vec<u16> = content.encode_utf16().collect();
    let found = RegExp::from_str(r"^guid:\s*([0-9a-f]{32})\s*$", "m")
        .ok()?
        .try_exec(&units)
        .ok()??;
    found.group(&units, 1).map(String::from_utf16_lossy)
}

/// Occurrences of `guid` in `line` as a whole 32-hex token, in any case.
#[allow(clippy::disallowed_methods)] // `len` is a byte offset here, not a length JavaScript sees.
fn count_guid_tokens(line: &str, guid: &str) -> usize {
    if guid.is_empty() {
        return 0;
    }
    let haystack = to_lower_case(line);
    let hex = |b: Option<&u8>| b.is_some_and(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let bytes = haystack.as_bytes();
    haystack
        .match_indices(guid)
        .filter(|&(at, found)| {
            !hex(at.checked_sub(1).and_then(|i| bytes.get(i))) && !hex(bytes.get(at + found.len()))
        })
        .count()
}

struct Scan<'a> {
    project: &'a str,
    target: &'a str,
    guid: String,
    max_depth: usize,
    max_results: usize,
    found: GuidScanResult,
    /// Real paths walked: a link back into a walked tree is not walked again.
    visited: HashSet<String>,
}

impl Scan<'_> {
    fn relative(&self, of: &str) -> String {
        path::relative(self.project, of, cwd)
    }

    fn full(&self) -> bool {
        self.found.references.len() >= self.max_results
    }

    fn cap(&mut self, before: String) {
        let max = self.max_results;
        self.found
            .incomplete
            .push(format!("result cap {max} reached before {before}"));
    }

    async fn directory(&mut self, dir: String, depth: usize) {
        if !self.visited.insert(dir.clone()) {
            return;
        }
        let relative = self.relative(&dir).replace('\\', "/");
        if depth > self.max_depth {
            let max = self.max_depth;
            self.found
                .incomplete
                .push(format!("depth cap {max} reached; not read: {relative}/"));
            return;
        }
        if self.full() {
            return self.cap(format!("{relative}/"));
        }
        let entries = match read_dir(&dir).await {
            Ok(entries) => entries,
            Err(e) => {
                let why = format!("unreadable directory {relative}/ ({})", code(&e));
                return self.found.incomplete.push(why);
            }
        };
        for entry in entries {
            let mut full = path::join(&[&dir, &entry.name]);
            let mut is_directory = entry.kind == sb_js::dir::Kind::Directory;

            if entry.kind == sb_js::dir::Kind::Symlink {
                // A symlinked folder or asset is part of the project to Unity.
                let Ok(target) = real_path(&full).await else {
                    continue;
                };
                let Ok(metadata) = stat(&target).await else {
                    continue;
                };
                let target_is_directory = metadata.is_dir();
                if !target_is_directory && !searchable(&entry.name) {
                    continue;
                }
                if target != self.project && !target.starts_with(&format!("{}/", self.project)) {
                    let why = format!(
                        "symlink {relative}/{} leads outside the project; not read",
                        entry.name
                    );
                    self.found.incomplete.push(why);
                    continue;
                }
                full = target;
                is_directory = target_is_directory;
            }

            if is_directory {
                if UNITY_EXCLUDED_DIRS.contains(&entry.name.as_str()) {
                    continue;
                }
                if self.full() {
                    return self.cap(format!("{relative}/{}/", entry.name));
                }
                self.deeper(full, depth + 1).await;
            } else if !searchable(&entry.name) {
                continue;
            } else if self.full() {
                return self.cap(format!("{relative}/{}", entry.name));
            } else {
                match read_file(&full).await {
                    Ok(content) => self.references(&full, &content),
                    Err(e) => {
                        let why =
                            format!("unreadable file {relative}/{} ({})", entry.name, code(&e));
                        self.found.incomplete.push(why);
                    }
                }
            }
        }
    }

    fn deeper(&mut self, dir: String, depth: usize) -> Pin<Box<dyn Future<Output = ()> + '_>> {
        Box::pin(self.directory(dir, depth))
    }

    fn references(&mut self, full: &str, content: &str) {
        let file_path = self.relative(full);
        for (i, line) in content.split('\n').enumerate() {
            if self.full() {
                break;
            }
            for _ in 0..count_guid_tokens(line, &self.guid) {
                self.found.references.push(GuidReference {
                    file_path: file_path.clone(),
                    line_number: i + 1,
                    guid: self.target.to_owned(),
                });
            }
        }
    }
}

/// Every reference to a GUID under the project's `Assets/`, `ProjectSettings/` and `Packages/`,
/// with the roots that were walked.
pub async fn scan_guid_references(
    project_path: &str,
    target_guid: &str,
    max_depth: usize,
    max_results: usize,
) -> GuidScanResult {
    let mut found = GuidScanResult::default();
    let resolved = path::resolve(&[project_path], cwd);
    let project = match real_path(&resolved).await {
        Ok(project) => project,
        Err(e) => {
            let why = format!("project path could not be resolved: {}", code(&e));
            found.incomplete.push(why);
            return found;
        }
    };
    let mut scan = Scan {
        project: &project,
        target: target_guid,
        guid: to_lower_case(target_guid),
        max_depth,
        max_results,
        found,
        visited: HashSet::new(),
    };
    for root in GUID_SCAN_ROOTS {
        let root_path = path::join(&[&project, root]);
        match stat(&root_path).await {
            Ok(metadata) if metadata.is_dir() => {}
            _ => continue,
        }
        scan.found.scanned_roots.push(root.to_owned());
        scan.directory(root_path, 0).await;
    }
    scan.found
}

/// Whether it is safe to delete a file, by looking for references to its GUID.
///
/// # Errors
///
/// The `RangeError` of a warning the logger cannot redact.
pub async fn check_safe_to_delete(
    project_path: &str,
    file_path: &str,
) -> Result<SafetyCheckResult, JsError> {
    let logger = get_logger_safe();
    let meta_path = path::join(&[project_path, &format!("{file_path}.meta")]);
    let mut result = SafetyCheckResult {
        safe: true,
        guid: None,
        references: Vec::new(),
        warning: None,
        scanned_roots: Vec::new(),
        scanned_file_types: Vec::new(),
        scan_incomplete: None,
    };
    // No `.meta` or no GUID: not a Unity-tracked asset.
    let Some(guid) = sb_rt::start({
        let meta_path = meta_path.clone();
        async move { extract_guid(&meta_path).await }
    })
    .await
    else {
        return Ok(result);
    };

    let scan = sb_rt::start({
        let (project, guid) = (project_path.to_owned(), guid.clone());
        async move {
            scan_guid_references(&project, &guid, GUID_SCAN_MAX_DEPTH, GUID_SCAN_MAX_RESULTS).await
        }
    })
    .await;
    let GuidScanResult {
        references,
        scanned_roots,
        incomplete,
    } = scan;
    result.guid = Some(guid.clone());
    if !scanned_roots.is_empty() {
        result.scanned_file_types = guid_scan_file_types();
    }
    result.scanned_roots = scanned_roots;

    // Self-references are the file and its own `.meta`; separators are normalized.
    let own = file_path.replace('\\', "/");
    let own_meta = format!("{own}.meta");
    let external: Vec<GuidReference> = references
        .into_iter()
        .filter(|r| {
            let at = r.file_path.replace('\\', "/");
            at != own && at != own_meta
        })
        .collect();

    let mut scan_note = String::new();
    if !incomplete.is_empty() {
        let first: Vec<String> = incomplete
            .iter()
            .take(5)
            .map(|r| format!("  {r}"))
            .collect();
        scan_note = format!(
            "\nReference scan did not finish ({} stop(s)):\n{}",
            incomplete.len(),
            first.join("\n")
        );
        if incomplete.len() > 5 {
            scan_note.push_str(&format!("\n  ... and {} more", incomplete.len() - 5));
        }
    }
    let stops = incomplete.len() as f64;

    if !external.is_empty() {
        let list: Vec<String> = external
            .iter()
            .take(5)
            .map(|r| format!("  {}:{}", r.file_path, r.line_number))
            .collect();
        let extra = if external.len() > 5 {
            format!("\n  ... and {} more", external.len() - 5)
        } else {
            String::new()
        };
        let least = if incomplete.is_empty() {
            ""
        } else {
            "at least "
        };
        let warning = format!(
            "WARNING: {file_path} (GUID: {guid}) is referenced by {least}{} file(s):\n{}{extra}\nDeleting this file may break asset references.{scan_note}",
            external.len(),
            list.join("\n")
        );
        let mut meta = Meta::new();
        meta.insert("filePath", file_path);
        meta.insert("guid", guid.as_str());
        meta.insert("referenceCount", external.len() as f64);
        meta.insert("scanIncomplete", stops);
        logger.warn("GUID safety check: file has references", Some(meta))?;
        result.safe = false;
        result.references = external;
        result.warning = Some(warning);
        result.scan_incomplete = (!incomplete.is_empty()).then_some(incomplete);
        return Ok(result);
    }

    if !incomplete.is_empty() {
        // An unfinished scan is not an all-clear.
        let warning = format!(
            "WARNING: {file_path} (GUID: {guid}) — no reference found in the part of {}/ that was read, but the scan did not finish, so this is not a verified all-clear. Not deleting on an unverified verdict.{scan_note}",
            result.scanned_roots.join("/, ")
        );
        let mut meta = Meta::new();
        meta.insert("filePath", file_path);
        meta.insert("guid", guid.as_str());
        meta.insert("scanIncomplete", stops);
        logger.warn(
            "GUID safety check: scan incomplete, refusing to call delete safe",
            Some(meta),
        )?;
        result.safe = false;
        result.warning = Some(warning);
        result.scan_incomplete = Some(incomplete);
        return Ok(result);
    }

    if result.scanned_roots.is_empty() {
        // Nothing was read, so nothing was verified.
        let roots: Vec<String> = GUID_SCAN_ROOTS.iter().map(|r| format!("{r}/")).collect();
        let roots = roots.join(", ");
        let warning = format!(
            "WARNING: {file_path} (GUID: {guid}) is a Unity-tracked asset, but none of {roots} exists under the project path, so references to it were never looked for. Not deleting on an unverified verdict."
        );
        let mut meta = Meta::new();
        meta.insert("filePath", file_path);
        meta.insert("guid", guid.as_str());
        logger.warn(
            "GUID safety check: no scan root under the project path, refusing to call delete safe",
            Some(meta),
        )?;
        result.safe = false;
        result.warning = Some(warning);
        result.scan_incomplete = Some(vec![format!(
            "no scan root ({roots}) under the project path"
        )]);
        return Ok(result);
    }
    Ok(result)
}
