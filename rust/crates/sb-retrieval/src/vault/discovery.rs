//! `vault/discovery.ts`. `answered(..).await` stands for one `await` of an `fs/promises` call,
//! which is answered on a later turn of the loop.

use std::fs;

use sb_contracts::vault::vault_interface::{VaultFile, VaultFileKind, VaultFileLang};

use sb_rt::{set_immediate, yield_now};

use super::error::VaultError;
use super::node;
use super::path_policy::{
    IGNORE_DIRS, is_indexable_vault_path, is_path_gone_error, is_secret_like_json,
    lang_for_vault_path,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnityRoots {
    pub assets: &'static str,
    pub project_settings: &'static str,
    pub packages: &'static str,
}

/// The answer of a file call, a turn of the loop after it was made.
pub(crate) async fn answered<T>(value: T) -> T {
    set_immediate().await;
    value
}

pub async fn discover_unity_roots(root: &str) -> Option<UnityRoots> {
    let required = [
        "Assets",
        "ProjectSettings/ProjectVersion.txt",
        "Packages/manifest.json",
    ];
    for rel in required {
        if answered(fs::metadata(node::join(&[root, rel])))
            .await
            .is_err()
        {
            return None;
        }
    }
    Some(UnityRoots {
        assets: "Assets",
        project_settings: "ProjectSettings",
        packages: "Packages",
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexableFileScan {
    pub files: Vec<VaultFile>,
    /// Directories and files the walk could not read for a reason other than "it is gone"
    /// (`.` for the root). What lies under them was not listed, which is not deleted.
    pub unreadable: Vec<String>,
}

/// Whether `rel_path` is, or lies under, a path the walk could not read.
pub fn is_under_unreadable(rel_path: &str, unreadable: &[String]) -> bool {
    unreadable.iter().any(|u| {
        u == "."
            || rel_path == u
            || rel_path
                .strip_prefix(u.as_str())
                .is_some_and(|r| r.starts_with('/'))
    })
}

/// `readdir(dir, { withFileTypes: true })`, in the order libuv gives.
pub(crate) fn read_dir(dir: &str) -> Result<Vec<(String, Option<fs::FileType>)>, VaultError> {
    let failed = |error: std::io::Error| VaultError::fs(&error, &format!("scandir '{dir}'"));
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        entries.push((entry.file_name(), entry.file_type().ok()));
    }
    sb_js::dir::libuv_order(&mut entries, |entry| entry.0.clone());
    Ok(entries
        .into_iter()
        .map(|(name, kind)| (name.to_string_lossy().into_owned(), kind))
        .collect())
}

fn rel_of(root: &str, full: &str) -> String {
    node::relative(root, full).replace('\\', "/")
}

pub async fn scan_indexable_files(root: &str) -> IndexableFileScan {
    let mut out = IndexableFileScan::default();
    // The recursion of `walk` as a list: the entries still to visit of each open directory. The
    // `await` of each `walk` resumes a tick after it ends.
    let mut open = Vec::new();
    let mut enter = Some(root.to_owned());
    loop {
        if let Some(dir) = enter.take() {
            match answered(read_dir(&dir)).await {
                Ok(entries) => open.push((dir, entries.into_iter())),
                // Deleted in mid-walk: its files are gone. Anything else left them unlisted.
                Err(error) => {
                    if !is_path_gone_error(&error) {
                        let rel = rel_of(root, &dir);
                        out.unreadable
                            .push(if rel.is_empty() { ".".to_owned() } else { rel });
                    }
                    yield_now().await;
                }
            }
        }
        let Some((dir, entries)) = open.last_mut() else {
            return out;
        };
        let Some((name, kind)) = entries.next() else {
            open.pop();
            yield_now().await;
            continue;
        };
        // Symbolic links are left out, so the walk stays in the tree.
        if IGNORE_DIRS.contains(&name.as_str()) || kind.is_some_and(|k| k.is_symlink()) {
            continue;
        }
        let full = node::join(&[dir, &name]);
        if kind.is_some_and(|k| k.is_dir()) {
            enter = Some(full);
        } else if kind.is_some_and(|k| k.is_file()) {
            let rel_path = rel_of(root, &full);
            let Some(lang) = lang_for_vault_path(&rel_path) else {
                continue;
            };
            if lang == VaultFileLang::Json && is_secret_like_json(&name) {
                continue;
            }
            let stats = match answered(node::stat(&full)).await {
                Ok(stats) => stats,
                Err(error) => {
                    if !is_path_gone_error(&error) {
                        out.unreadable.push(rel_path);
                    }
                    continue;
                }
            };
            if !is_indexable_vault_path(&rel_path, stats.len() as f64) {
                continue;
            }
            let kind = match lang {
                VaultFileLang::Markdown => VaultFileKind::Doc,
                VaultFileLang::Json => VaultFileKind::Config,
                _ => VaultFileKind::Source,
            };
            out.files.push(VaultFile {
                path: rel_path,
                blob_hash: String::new(),
                mtime_ms: node::mtime_ms(&stats),
                size: stats.len() as f64,
                lang,
                kind,
                indexed_at: 0.0,
            });
        }
    }
}
