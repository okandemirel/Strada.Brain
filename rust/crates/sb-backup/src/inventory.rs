//! What an installation keeps: the roots, the databases in each and the retained attachment
//! bytes beside them.

use std::collections::{HashMap, HashSet};
use std::fs;

use sb_js::path;
use sb_values::spool::{PENDING_ATTACHMENT_DIR, RETAINED_ATTACHMENT_DIR};

use crate::Error;
use crate::fs_safety::{self, exists, is_file, read_dir, realpath, resolve, resolve_given, stat};

pub const MEMORY_DATABASE_FILES: &[&str] = &[
    "campaigns.db",
    "canvas.db",
    "daemon.db",
    "dynamic-profiles.db",
    "framework-knowledge.db",
    "goals.db",
    "identity.db",
    "learning.db",
    "memory.db",
    "model-intelligence.db",
    "provider-preferences.db",
    "task-checkpoints.db",
    "tasks.db",
    "web-attachments.db",
    "web-identities.db",
];
pub const STRADA_HOME_DATABASE_FILES: &[&str] = &["hub-owners.db", "trusted-skills.db"];
/// Directories under the memory root whose whole tree holds databases.
pub const MEMORY_DATABASE_DIRECTORIES: &[&str] = &["agentdb", "agents"];
pub const PROJECT_DATABASE_FILES: &[&str] = &["delivery-packages.db"];
pub const PROJECT_DATA_DIR: &str = ".strada";

pub const MEMORY_ROOT_NAME: &str = "memory";
pub const STRADA_HOME_ROOT_NAME: &str = "strada-home";
pub const USER_HOME_ROOT_NAME: &str = "user-home";
pub const PROJECT_ROOT_NAME: &str = "project";

/// Where to look. Both homes default to what the runtime itself resolves.
#[derive(Clone, Debug, Default)]
pub struct RuntimeDatabaseOptions {
    pub memory_root: String,
    pub strada_home: Option<String>,
    pub user_home: Option<String>,
    pub project_root: Option<String>,
}

/// One directory the runtime keeps databases in.
#[derive(Clone, Debug)]
pub struct DatabaseRoot {
    pub name: &'static str,
    pub path: String,
    pub known: Vec<&'static str>,
    pub directories: &'static [&'static str],
}

/// The roots, one per directory: a second label for a directory gives its names to the first.
pub fn runtime_database_roots(
    options: &RuntimeDatabaseOptions,
) -> Result<Vec<DatabaseRoot>, Error> {
    let strada_home = match &options.strada_home {
        Some(home) => home.clone(),
        None => sb_sqlite::current_strada_home(),
    };
    let user_home = match &options.user_home {
        Some(home) => home.clone(),
        None => sb_log::runtime_paths::home_dir(),
    };
    let root = |name, path: &str, known: &[&'static str], directories| {
        Ok::<_, Error>(DatabaseRoot {
            name,
            path: resolve_given(path)?,
            known: known.to_vec(),
            directories,
        })
    };
    let mut candidates = vec![
        root(
            MEMORY_ROOT_NAME,
            &options.memory_root,
            MEMORY_DATABASE_FILES,
            MEMORY_DATABASE_DIRECTORIES,
        )?,
        root(
            STRADA_HOME_ROOT_NAME,
            &strada_home,
            STRADA_HOME_DATABASE_FILES,
            &[],
        )?,
        root(
            USER_HOME_ROOT_NAME,
            &path::join(&[&user_home, ".strada"]),
            STRADA_HOME_DATABASE_FILES,
            &[],
        )?,
    ];
    if let Some(project) = &options.project_root {
        candidates.push(root(
            PROJECT_ROOT_NAME,
            &path::join(&[project, PROJECT_DATA_DIR]),
            PROJECT_DATABASE_FILES,
            &[],
        )?);
    }
    let mut roots: Vec<DatabaseRoot> = Vec::new();
    for candidate in candidates {
        // Only the memory root has directories and it comes first: there are none to merge.
        match roots.iter_mut().find(|r| r.path == candidate.path) {
            None => roots.push(candidate),
            Some(existing) => {
                for name in candidate.known {
                    if !existing.known.contains(&name) {
                        existing.known.push(name);
                    }
                }
            }
        }
    }
    Ok(roots)
}

/// A symbolic link to a backed-up database, placed like an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEntry {
    pub root: String,
    pub relative: String,
    pub source: String,
}

/// One file to back up, with what a restore needs to place it.
#[derive(Clone, Debug)]
pub struct RuntimeFile {
    pub source: String,
    pub root: &'static str,
    pub root_path: String,
    pub relative: String,
    /// Inventoried names that are symbolic links to this file.
    pub links: Vec<LinkEntry>,
}

/// One key per file however its directory is spelled; a linked file keeps its own.
fn file_identity(file: &str) -> String {
    match realpath(&path::dirname(file)) {
        Ok(dir) => path::join(&[&dir, path::basename(file)]),
        Err(_) => resolve(file),
    }
}

fn add_files(
    files: &mut Vec<RuntimeFile>,
    seen: &mut HashSet<String>,
    root: &DatabaseRoot,
    sources: Vec<String>,
) {
    for source in sources {
        if seen.insert(file_identity(&source)) {
            files.push(RuntimeFile {
                relative: fs_safety::relative(&root.path, &source),
                source,
                root: root.name,
                root_path: root.path.clone(),
                links: Vec::new(),
            });
        }
    }
}

/// Every runtime database across every root; the first root that holds a file owns it.
pub fn inventory_runtime_databases(
    options: &RuntimeDatabaseOptions,
) -> Result<Vec<RuntimeFile>, Error> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for root in runtime_database_roots(options)? {
        let found = list_runtime_databases(&root.path, &root.known, root.directories)?;
        add_files(&mut files, &mut seen, &root, found);
    }
    Ok(fold_file_links(files))
}

/// A link to a listed file is carried by that file's entry, not by one of its own.
fn fold_file_links(files: Vec<RuntimeFile>) -> Vec<RuntimeFile> {
    let inode = |m: fs::Metadata, at: &str| sb_log::node_fs::identity(&m, at).ok();
    let mut regular = HashMap::new();
    let mut linked = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        let Ok(leaf) = fs::symlink_metadata(sb_log::node_fs::named(&file.source)) else {
            continue;
        };
        if leaf.is_file() {
            if let Some(key) = inode(leaf, &file.source) {
                regular.insert(key, index);
            }
        } else if leaf.is_symlink()
            && let Ok(target) = fs::metadata(sb_log::node_fs::named(&file.source))
            && let Some(key) = inode(target, &file.source)
        {
            linked.insert(index, key);
        }
    }
    let folded: HashMap<usize, usize> = linked
        .into_iter()
        .filter_map(|(link, key)| regular.get(&key).map(|&target| (link, target)))
        .collect();
    let mut links: HashMap<usize, Vec<LinkEntry>> = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        if let Some(&target) = folded.get(&index) {
            links.entry(target).or_default().push(LinkEntry {
                root: file.root.to_owned(),
                relative: file.relative.clone(),
                source: file.source.clone(),
            });
        }
    }
    files
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !folded.contains_key(index))
        .map(|(index, mut file)| {
            file.links = links.remove(&index).unwrap_or_default();
            file
        })
        .collect()
}

/// Every retained blob across every root: the bytes a database row points at.
pub fn inventory_runtime_blobs(
    options: &RuntimeDatabaseOptions,
) -> Result<Vec<RuntimeFile>, Error> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for root in runtime_database_roots(options)? {
        let spool = path::join(&[&root.path, RETAINED_ATTACHMENT_DIR]);
        let mut found = Vec::new();
        list_spool_files(&spool, &mut HashSet::new(), &mut found)?;
        add_files(&mut files, &mut seen, &root, found);
    }
    Ok(files)
}

/// Every file under a spool, the staging directory left out.
fn list_spool_files(
    dir: &str,
    walked: &mut HashSet<String>,
    out: &mut Vec<String>,
) -> Result<(), Error> {
    if !exists(dir) || !stat(dir)?.is_dir() {
        return Ok(());
    }
    walked.insert(realpath(dir)?);
    let mut entries = read_dir(dir)?;
    entries.sort_by(|a, b| sb_js::locale_compare(&a.0, &b.0));
    for (name, kind) in entries {
        if name == PENDING_ATTACHMENT_DIR {
            continue;
        }
        let full = path::join(&[dir, &name]);
        if kind.is_dir() {
            list_spool_files(&full, walked, out)?;
        } else if kind.is_file() {
            out.push(full);
        }
    }
    Ok(())
}

fn database_name(name: &str) -> bool {
    name.ends_with(".db")
}

fn sorted_names(dir: &str) -> Result<Vec<String>, Error> {
    let mut names: Vec<String> = read_dir(dir)?.into_iter().map(|(name, _)| name).collect();
    names.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok(names)
}

/// The database files of one directory: the known names, any other `*.db` there, then every
/// `*.db` in the trees under `directories`. A sidecar ends in `-wal` and the like, so none is
/// listed.
pub fn list_runtime_databases(
    dir: &str,
    known: &[&str],
    directories: &[&str],
) -> Result<Vec<String>, Error> {
    let mut found = Vec::new();
    if !exists(dir) {
        return Ok(found);
    }
    let mut seen = HashSet::new();
    let mut add = |name: &str| {
        let full = path::join(&[dir, name]);
        if !seen.contains(name) && is_file(&full) {
            seen.insert(name.to_owned());
            found.push(full);
        }
    };
    for name in known {
        add(name);
    }
    for name in sorted_names(dir)? {
        if database_name(&name) {
            add(&name);
        }
    }
    // One set for every tree: a directory reached from two of them is walked once.
    let mut visited = HashSet::new();
    for sub in directories {
        let mut nested = Vec::new();
        list_nested_databases(&path::join(&[dir, sub]), &mut visited, &mut nested)?;
        for file in nested {
            add(&fs_safety::relative(dir, &file));
        }
    }
    Ok(found)
}

/// Every `*.db` in a tree; linked directories are followed and each real one walked once.
fn list_nested_databases(
    dir: &str,
    visited: &mut HashSet<String>,
    out: &mut Vec<String>,
) -> Result<(), Error> {
    if !stat(dir).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    let Ok(real) = realpath(dir) else {
        return Ok(());
    };
    if !visited.insert(real) {
        return Ok(());
    }
    for name in sorted_names(dir)? {
        let full = path::join(&[dir, &name]);
        if database_name(&name) {
            out.push(full);
        } else {
            list_nested_databases(&full, visited, out)?;
        }
    }
    Ok(())
}

/// The real directories a backup of this root walks into. A restore may place a file in one of
/// them although it is outside the root on disk. Read from the live tree, never the manifest.
pub(crate) fn walked_directories(root_name: &str, root_path: &str) -> Vec<String> {
    let mut walked = HashSet::new();
    // A tree that cannot be read only trusts fewer links.
    if root_name == MEMORY_ROOT_NAME {
        for sub in MEMORY_DATABASE_DIRECTORIES {
            let tree = path::join(&[root_path, sub]);
            let _ = list_nested_databases(&tree, &mut walked, &mut Vec::new());
        }
    }
    let spool = path::join(&[root_path, RETAINED_ATTACHMENT_DIR]);
    let _ = list_spool_files(&spool, &mut walked, &mut Vec::new());
    walked.into_iter().collect()
}
