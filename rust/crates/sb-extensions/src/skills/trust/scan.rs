//! The walk of a skill directory: every regular file hashed, sorted by path, each as
//! `<relpath>\0<bytes>\0`, and the code among them checked for imports that leave.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::File;
use std::future::{Future, ready};
use std::io::Read;
use std::pin::Pin;
use std::rc::Rc;

use sb_js::{cmp16, path, to_lower_case};
use sb_log::node_fs::named;
use sb_rt::start;
use sha2::{Digest, Sha256};

use crate::error::SkillError;
use crate::skills::skill_entry_point::find_skill_entry_point;
use crate::skills::skill_import_scan::{
    HASH_EXCLUDED_DIRS, HashedSkillTree, cwd, find_outside_imports, find_outside_package_targets,
    is_skill_code_file,
};

/// Budget for one scan; exceeding any of these fails closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkillScanLimits {
    pub max_files: f64,
    /// Maximum total bytes streamed into the hash.
    pub max_bytes: f64,
    /// A path with more segments than this is out of budget.
    pub max_depth: f64,
}

pub const SKILL_SCAN_MAX_FILES: f64 = 5_000.0;
pub const SKILL_SCAN_MAX_BYTES: f64 = 200.0 * 1024.0 * 1024.0;
pub const SKILL_SCAN_MAX_DEPTH: f64 = 12.0;
pub const DEFAULT_SKILL_SCAN_LIMITS: SkillScanLimits = SkillScanLimits {
    max_files: SKILL_SCAN_MAX_FILES,
    max_bytes: SKILL_SCAN_MAX_BYTES,
    max_depth: SKILL_SCAN_MAX_DEPTH,
};
const SCAN_CHUNK_BYTES: usize = 64 * 1024;
/// A code file larger than this is not held for the import check; it is refused instead.
pub const SKILL_IMPORT_CHECK_MAX_FILE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Files,
    Bytes,
    Depth,
}

impl Limit {
    pub fn as_str(self) -> &'static str {
        match self {
            Limit::Files => "files",
            Limit::Bytes => "bytes",
            Limit::Depth => "depth",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkillScanLimitBreach {
    pub limit: Limit,
    pub max: f64,
    /// Where the budget ran out, from the skill directory.
    pub at: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkillContentScan {
    pub file_count: usize,
    pub byte_count: u64,
    /// Every symlink met; none is followed.
    pub symlinks: Vec<String>,
    /// The top-level entry point, as named on disk.
    pub entry_point: Option<String>,
    /// `<relpath>: <specifier>` of what leaves the skill directory or cannot be checked.
    pub outside_imports: Vec<String>,
    /// `None` exactly when `exceeded` is set.
    pub sha256: Option<String>,
    pub exceeded: Option<SkillScanLimitBreach>,
}

#[derive(Default)]
struct Walked {
    files: Vec<String>,
    dirs: HashSet<String>,
    symlinks: Vec<String>,
    entry_point: Option<String>,
    exceeded: Option<SkillScanLimitBreach>,
}

fn to_rel(skill_path: &str, full: &str) -> String {
    path::relative(skill_path, full, cwd).replace(path::SEP, "/")
}

/// Lists `dir`, whose entries have `depth` path segments.
fn walk(
    state: Rc<RefCell<Walked>>,
    skill_path: Rc<str>,
    limits: SkillScanLimits,
    dir: String,
    depth: f64,
) -> Pin<Box<dyn Future<Output = ()>>> {
    Box::pin(async move {
        let Ok(entries) = ready(sb_js::dir::read_dir_sorted(&dir)).await else {
            return;
        };
        {
            let mut state = state.borrow_mut();
            state.dirs.insert(to_rel(&skill_path, &dir));
            if depth == 1.0 {
                // Decided from the whole top listing, before a limit can stop the scan.
                let names: Vec<&str> = entries
                    .iter()
                    .filter(|e| e.kind != sb_js::dir::Kind::Directory)
                    .map(|e| e.name.as_str())
                    .collect();
                state.entry_point = find_skill_entry_point(&names).map(|m| m.name);
            }
        }
        for entry in entries {
            if state.borrow().exceeded.is_some() {
                return;
            }
            let full = path::join(&[&dir, &entry.name]);
            let breach = |limit, max| SkillScanLimitBreach {
                limit,
                max,
                at: to_rel(&skill_path, &full),
            };
            match entry.kind {
                sb_js::dir::Kind::Symlink => {
                    state.borrow_mut().symlinks.push(to_rel(&skill_path, &full));
                }
                sb_js::dir::Kind::Directory => {
                    if HASH_EXCLUDED_DIRS.contains(&entry.name.as_str()) {
                        continue;
                    }
                    if depth + 1.0 > limits.max_depth {
                        state.borrow_mut().exceeded = Some(breach(Limit::Depth, limits.max_depth));
                        return;
                    }
                    start(walk(
                        state.clone(),
                        skill_path.clone(),
                        limits,
                        full,
                        depth + 1.0,
                    ))
                    .await;
                }
                sb_js::dir::Kind::File => {
                    let count = state.borrow().files.len();
                    if (count + 1) as f64 > limits.max_files {
                        state.borrow_mut().exceeded = Some(breach(Limit::Files, limits.max_files));
                        return;
                    }
                    state.borrow_mut().files.push(full);
                }
                sb_js::dir::Kind::Other => {}
            }
        }
    })
}

/// Hashes every regular file under `skill_path`; `None` when it holds none (or cannot be read).
pub async fn scan_skill_content(
    skill_path: String,
    limits: Option<SkillScanLimits>,
) -> Result<Option<SkillContentScan>, SkillError> {
    let limits = limits.unwrap_or(DEFAULT_SKILL_SCAN_LIMITS);
    let state = Rc::new(RefCell::new(Walked::default()));
    let root: Rc<str> = skill_path.as_str().into();
    start(walk(state.clone(), root, limits, skill_path.clone(), 1.0)).await;
    let Walked {
        files,
        dirs,
        mut symlinks,
        entry_point,
        mut exceeded,
    } = state.take();
    if files.is_empty() && symlinks.is_empty() && exceeded.is_none() {
        return Ok(None);
    }
    symlinks.sort_by(|a, b| cmp16(a, b));

    let mut rels: Vec<(String, String)> = files
        .into_iter()
        .map(|full| (to_rel(&skill_path, &full), full))
        .collect();
    rels.sort_by(|a, b| cmp16(&a.0, &b.0));
    let mut hash = Sha256::new();
    let mut chunk = vec![0_u8; SCAN_CHUNK_BYTES];
    let mut byte_count = 0_u64;
    let mut outside_imports = Vec::new();
    // A relative import must reach something in this listing: the walk sees `.git` only by that
    // name, and a path can reach it under others.
    let hashed = HashedSkillTree {
        files: rels.iter().map(|(rel, _)| rel.clone()).collect(),
        dirs,
    };
    for (rel, full) in &rels {
        if exceeded.is_some() {
            break;
        }
        hash.update(rel.as_bytes());
        hash.update([0]);
        // Code is checked for imports that leave, a package.json for a "main" that does, on
        // the same bytes that go into the hash. Any letter case of package.json.
        let is_manifest = to_lower_case(path::basename(rel)) == "package.json";
        let check_imports = is_manifest || is_skill_code_file(rel)?;
        let mut held = Vec::new();
        let mut file_bytes = 0_usize;
        let mut handle =
            ready(File::open(named(full)).map_err(|e| SkillError::fs(&e, "open", Some(full))))
                .await?;
        loop {
            let read = ready(
                handle
                    .read(&mut chunk)
                    .map_err(|e| SkillError::fs(&e, "read", None)),
            )
            .await;
            let read = match read {
                Ok(read) => read,
                Err(e) => {
                    ready(()).await; // close
                    return Err(e);
                }
            };
            if read == 0 {
                break;
            }
            byte_count += read as u64;
            if byte_count as f64 > limits.max_bytes {
                exceeded = Some(SkillScanLimitBreach {
                    limit: Limit::Bytes,
                    max: limits.max_bytes,
                    at: rel.clone(),
                });
                break;
            }
            let bytes = chunk.get(..read).unwrap_or_default();
            hash.update(bytes);
            file_bytes += read;
            if check_imports && file_bytes <= SKILL_IMPORT_CHECK_MAX_FILE_BYTES {
                held.extend_from_slice(bytes);
            }
        }
        drop(handle);
        ready(()).await; // close
        hash.update([0]);
        if check_imports && exceeded.is_none() {
            if file_bytes > SKILL_IMPORT_CHECK_MAX_FILE_BYTES {
                outside_imports.push(format!(
                    "{rel}: too large to check its imports (over {SKILL_IMPORT_CHECK_MAX_FILE_BYTES} bytes)"
                ));
            } else {
                let check = if is_manifest {
                    find_outside_package_targets
                } else {
                    find_outside_imports
                };
                let source = String::from_utf8_lossy(&held);
                for found in check(&skill_path, full, &source, Some(&hashed))? {
                    outside_imports.push(format!("{rel}: {found}"));
                }
            }
        }
    }
    let sha256 = exceeded
        .is_none()
        .then(|| hash.finalize().iter().map(|b| format!("{b:02x}")).collect());
    Ok(Some(SkillContentScan {
        file_count: rels.len(),
        byte_count,
        symlinks,
        entry_point,
        outside_imports,
        sha256,
        exceeded,
    }))
}

/// The hash of [`scan_skill_content`], or `None` when there is none.
pub async fn hash_skill_content(
    skill_path: String,
    limits: Option<SkillScanLimits>,
) -> Result<Option<String>, SkillError> {
    let scan = start(scan_skill_content(skill_path, limits)).await?;
    Ok(scan.and_then(|s| s.sha256))
}
