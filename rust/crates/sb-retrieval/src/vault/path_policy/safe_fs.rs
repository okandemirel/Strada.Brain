//! The checks that touch the disk. `answered(..).await` stands for one `await` of an `fs/promises`
//! call, or of the `import()` of it.

use crate::vault::discovery::answered;
use std::fs;
use std::io::Read;

use sb_contracts::vault::vault_interface::VaultFileLang;
use sb_rt::start;

use super::super::error::VaultError;
use super::super::node;
use super::policy::{
    MAX_INDEXABLE_FILE_BYTES, MAX_VAULT_ROOT_PATH_LENGTH, escapes, is_absolute_vault_path,
    is_ignored_vault_path, is_indexable_vault_path, is_path_gone_error,
    is_potentially_indexable_vault_path, is_secret_like_vault_path, lang_for_vault_path,
    normalize_vault_rel_path, reject_absolute_vault_path, validate_safe_vault_write_rel_path,
};

/// What [`get_indexable_file_info`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum IndexableFileInfo {
    Ok {
        abs_path: String,
        rel_path: String,
        size: f64,
        mtime_ms: f64,
        lang: VaultFileLang,
    },
    Refused {
        rel_path: String,
        reason: &'static str,
    },
}

pub async fn get_indexable_file_info(
    root_path: &str,
    rel_path: &str,
) -> Result<IndexableFileInfo, VaultError> {
    let refused = |rel_path: String, reason| IndexableFileInfo::Refused { rel_path, reason };
    if is_absolute_vault_path(rel_path) {
        return Ok(refused(rel_path.to_owned(), "absolute path"));
    }
    let normalized = normalize_vault_rel_path(rel_path);
    if !is_potentially_indexable_vault_path(&normalized) {
        return Ok(refused(normalized, "not indexable"));
    }
    let abs_path = resolve_inside_vault(root_path, &normalized)?;
    match judge_file(root_path.to_owned(), normalized.clone(), abs_path).await {
        // The caller deletes the file's rows on `missing`, so no other error may say it.
        Err(error) if is_path_gone_error(&error) => Ok(refused(normalized, "missing")),
        other => other,
    }
}

/// The `try` of [`get_indexable_file_info`].
async fn judge_file(
    root_path: String,
    normalized: String,
    abs_path: String,
) -> Result<IndexableFileInfo, VaultError> {
    let refused = |reason| IndexableFileInfo::Refused {
        rel_path: normalized.clone(),
        reason,
    };
    // The leaf first: the ancestors are walked only for a file that is there.
    let link_stats = answered(node::lstat(&abs_path)).await?;
    if link_stats.file_type().is_symlink() {
        return Ok(refused("symlink"));
    }
    if !link_stats.is_file() {
        return Ok(refused("not a file"));
    }
    if !is_indexable_vault_path(&normalized, link_stats.len() as f64) {
        return Ok(refused("not indexable"));
    }
    if start(has_symlink_ancestor_owned(
        root_path.clone(),
        abs_path.clone(),
    ))
    .await
    {
        return Ok(refused("symlink-ancestor"));
    }
    let real = start(real_rel_path_inside(root_path, abs_path.clone())).await?;
    let Some(real_rel_path) = real else {
        return Ok(refused("escapes vault root"));
    };
    // Judged again under the disk's spelling.
    if !is_potentially_indexable_vault_path(&real_rel_path) {
        return Ok(refused("not indexable"));
    }
    if start(is_likely_binary_file_owned(abs_path.clone())).await? {
        return Ok(refused("binary-content"));
    }
    let Some(lang) = lang_for_vault_path(&normalized) else {
        return Ok(refused("unsupported extension"));
    };
    Ok(IndexableFileInfo::Ok {
        abs_path,
        rel_path: normalized,
        size: link_stats.len() as f64,
        mtime_ms: node::mtime_ms(&link_stats),
        lang,
    })
}

async fn has_symlink_ancestor_owned(root_path: String, abs_path: String) -> bool {
    has_symlink_ancestor(&root_path, &abs_path).await
}

/// Whether a directory between `root_path` and `abs_path`, both left out, is a symbolic link.
pub async fn has_symlink_ancestor(root_path: &str, abs_path: &str) -> bool {
    let rel = node::relative(root_path, abs_path);
    if rel.is_empty() || rel == "." || rel.starts_with("..") {
        return false;
    }
    let mut segments: Vec<&str> = rel.split(node::SEP).filter(|s| !s.is_empty()).collect();
    segments.pop();
    let mut current = root_path.to_owned();
    for segment in segments {
        current = node::resolve(&[&current, segment]);
        match answered(node::lstat(&current)).await {
            Ok(stats) if stats.file_type().is_symlink() => return true,
            Ok(_) => {}
            // A missing ancestor leaks nothing; the lstat of the leaf fails by itself.
            Err(_) => return false,
        }
    }
    false
}

const BINARY_SAMPLE_BYTES: usize = 8 * 1024;
const REPLACEMENT_CHAR_THRESHOLD: usize = 5;

async fn is_likely_binary_file_owned(abs_path: String) -> Result<bool, VaultError> {
    is_likely_binary_file(&abs_path).await
}

/// A NUL byte in the first 8 KiB, or more than a few bytes that are no UTF-8.
pub async fn is_likely_binary_file(abs_path: &str) -> Result<bool, VaultError> {
    answered(()).await;
    let mut handle = match answered(fs::File::open(sb_log::node_fs::named(abs_path))).await {
        Ok(handle) => handle,
        // Node's open takes a directory and its read fails, which is not caught.
        Err(error) if crate::rag::fsx::is_directory_refusal(&error, abs_path) => {
            return Err(VaultError::fs(
                &sb_log::node_fs::node_error("EISDIR"),
                "read",
            ));
        }
        Err(_) => return Ok(false),
    };
    let mut buf = vec![0u8; BINARY_SAMPLE_BYTES];
    let read = answered(handle.read(&mut buf)).await;
    // `finally { await handle.close() }`
    drop(handle);
    answered(()).await;
    let read = read.map_err(|error| VaultError::fs(&error, "read"))?;
    let slice = buf.get(..read).unwrap_or_default();
    if slice.is_empty() {
        return Ok(false);
    }
    if slice.contains(&0) {
        return Ok(true);
    }
    if std::str::from_utf8(slice).is_ok() {
        return Ok(false);
    }
    let replacements = String::from_utf8_lossy(slice)
        .chars()
        .filter(|c| *c == '\u{fffd}')
        .count();
    Ok(replacements > REPLACEMENT_CHAR_THRESHOLD)
}

pub async fn resolve_safe_vault_read_path(
    root_path: &str,
    rel_path: &str,
) -> Result<String, VaultError> {
    reject_absolute_vault_path(rel_path)?;
    let normalized = normalize_vault_rel_path(rel_path);
    let not_allowed = || VaultError::failed(format!("vault path is not allowed: {rel_path}"));
    if is_ignored_vault_path(&normalized) || is_secret_like_vault_path(&normalized) {
        return Err(not_allowed());
    }
    let abs_path = resolve_inside_vault(root_path, &normalized)?;
    let symlinked = || VaultError::failed(format!("vault path uses a symlink: {rel_path}"));
    if start(has_symlink_ancestor_owned(
        root_path.to_owned(),
        abs_path.clone(),
    ))
    .await
    {
        return Err(symlinked());
    }
    let link_stats = answered(node::lstat(&abs_path)).await?;
    if link_stats.file_type().is_symlink() {
        return Err(symlinked());
    }
    if !link_stats.is_file() {
        return Err(VaultError::failed(format!(
            "vault path is not a file: {rel_path}"
        )));
    }
    if link_stats.len() as f64 > MAX_INDEXABLE_FILE_BYTES {
        return Err(VaultError::failed(format!(
            "vault path is too large: {rel_path}"
        )));
    }
    let real_rel_path = start(assert_realpath_inside(
        root_path.to_owned(),
        abs_path.clone(),
    ))
    .await?;
    // A file system that ignores case opens `.git/HEAD` for `.GIT/HEAD`, so the rules run again
    // on the name the disk gives the file.
    if is_ignored_vault_path(&real_rel_path) || is_secret_like_vault_path(&real_rel_path) {
        return Err(not_allowed());
    }
    Ok(abs_path)
}

pub async fn prepare_safe_vault_write_path(
    root_path: &str,
    rel_path: &str,
    content_bytes: f64,
) -> Result<String, VaultError> {
    let normalized = validate_safe_vault_write_rel_path(rel_path, content_bytes)?;
    let abs_path = resolve_inside_vault(root_path, &normalized)?;
    let symlinked = || VaultError::failed(format!("vault path uses a symlink: {rel_path}"));
    // Before the mkdir, which through a linked directory would make directories outside.
    if start(has_symlink_ancestor_owned(
        root_path.to_owned(),
        abs_path.clone(),
    ))
    .await
    {
        return Err(symlinked());
    }
    let parent = node::dirname(&abs_path);
    answered(node::make_dirs(&parent)).await?;
    start(assert_realpath_inside(root_path.to_owned(), parent)).await?;
    let checked: Result<(), VaultError> = async {
        let link_stats = answered(node::lstat(&abs_path)).await?;
        if link_stats.file_type().is_symlink() {
            return Err(symlinked());
        }
        start(assert_realpath_inside(
            root_path.to_owned(),
            abs_path.clone(),
        ))
        .await?;
        Ok(())
    }
    .await;
    // By the message: a system error of a path with "symlink" in it is thrown on too.
    match checked {
        Err(error) if error.to_string().contains("symlink") => Err(error),
        _ => Ok(abs_path),
    }
}

/// `{ ok: true, realPath }` or `{ ok: false, error }` of [`resolve_existing_vault_root`].
pub type VaultRoot = Result<String, &'static str>;

pub async fn resolve_existing_vault_root(root_path: &str) -> VaultRoot {
    if root_path.is_empty()
        || sb_js::len16(root_path) > MAX_VAULT_ROOT_PATH_LENGTH
        || root_path.contains('\0')
    {
        return Err("invalid rootPath");
    }
    if !node::is_absolute(root_path) {
        return Err("rootPath must be absolute");
    }
    match answered(node::lstat(root_path)).await {
        Ok(stats) if stats.file_type().is_symlink() => {
            return Err("rootPath must not be a symlink");
        }
        Ok(_) => {}
        Err(_) => return Err("path does not exist"),
    }
    let Ok(real_path) = answered(node::realpath(root_path)).await else {
        return Err("path does not exist");
    };
    match answered(node::stat(&real_path)).await {
        Ok(stats) if stats.is_dir() => Ok(real_path),
        Ok(_) => Err("path is not a directory"),
        Err(_) => Err("path is not accessible"),
    }
}

async fn resolve_root_owned(root_path: String) -> VaultRoot {
    resolve_existing_vault_root(&root_path).await
}

pub async fn is_vault_root_allowed(root_path: &str, allowed_root_paths: &[String]) -> bool {
    let Ok(root) = start(resolve_root_owned(root_path.to_owned())).await else {
        return false;
    };
    for allowed_root_path in allowed_root_paths {
        let Ok(allowed) = start(resolve_root_owned(allowed_root_path.clone())).await else {
            continue;
        };
        if is_inside_or_equal(&root, &allowed) {
            return true;
        }
    }
    false
}

fn resolve_inside_vault(root_path: &str, rel_path: &str) -> Result<String, VaultError> {
    reject_absolute_vault_path(rel_path)?;
    let abs_path = node::resolve(&[root_path, rel_path]);
    let rel = node::relative(root_path, &abs_path);
    if rel == ".." || rel.starts_with(&format!("..{}", node::SEP)) || node::is_absolute(&rel) {
        return Err(escapes(rel_path));
    }
    Ok(abs_path)
}

/// `path` relative to the root, both as the file system spells them; nothing when the real path
/// lies outside the real root. The two `realpath`s are one `await`, of `Promise.all`.
async fn real_rel_path_inside(
    root_path: String,
    path: String,
) -> Result<Option<String>, VaultError> {
    let (root_real, path_real) =
        answered((node::realpath(&root_path), node::realpath(&path))).await;
    let (root_real, path_real) = (root_real?, path_real?);
    Ok(is_inside_or_equal(&path_real, &root_real).then(|| node::relative(&root_real, &path_real)))
}

async fn assert_realpath_inside(root_path: String, path: String) -> Result<String, VaultError> {
    let real = start(real_rel_path_inside(root_path, path.clone())).await?;
    real.ok_or_else(|| escapes(&path))
}

fn is_inside_or_equal(candidate_path: &str, root_path: &str) -> bool {
    let mut root_with_sep = root_path.to_owned();
    if !root_with_sep.ends_with(node::SEP) {
        root_with_sep.push(node::SEP);
    }
    candidate_path == root_path || candidate_path.starts_with(&root_with_sep)
}
