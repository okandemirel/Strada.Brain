//! The rules on names: ignored folders, secret files, languages and sizes.

use std::cell::RefCell;

use sb_contracts::vault::vault_interface::VaultFileLang;
use sb_js::Regex;
use sb_rt::common::path_containment::{NATIVE, is_at_or_inside};
use sb_security::security::path_guard::is_sensitive_path;
use sb_security::vault::path_policy::canonical_vault_path;

use super::super::error::VaultError;
use super::super::node;

pub const IGNORE_DIRS: [&str; 9] = [
    "Library",
    "Temp",
    "Logs",
    "obj",
    "bin",
    ".git",
    "node_modules",
    ".strada",
    ".obsidian",
];
pub const MAX_INDEXABLE_FILE_BYTES: f64 = (2 * 1024 * 1024) as f64;
/// In UTF-16 code units.
pub const MAX_VAULT_ROOT_PATH_LENGTH: usize = 1024;

/// `EXT_LANG[extension]`.
pub fn ext_lang(extension: &str) -> Option<VaultFileLang> {
    Some(match extension {
        ".cs" => VaultFileLang::Csharp,
        ".ts" | ".tsx" => VaultFileLang::Typescript,
        ".md" => VaultFileLang::Markdown,
        ".json" => VaultFileLang::Json,
        ".hlsl" | ".shader" | ".cginc" => VaultFileLang::Hlsl,
        _ => return None,
    })
}

const JSON_SECRET_BASENAME: &str =
    r"^(appsettings.*|\.env.*|secrets?.*|credentials?.*|.*\.secrets\..*|.*\.credentials\..*)\.json$";
/// A secret file is the word itself plus extensions; JSON keeps the broader prefix rule above.
const SECRET_BASENAME: &str = r"^(\.env.*|(secrets?|credentials?)(\..*)?)$";

fn matches(pattern: &'static str, name: &str) -> bool {
    thread_local! {
        static COMPILED: RefCell<Vec<(&'static str, Regex)>> = const { RefCell::new(Vec::new()) };
    }
    COMPILED.with_borrow_mut(|compiled| {
        if !compiled.iter().any(|(p, _)| *p == pattern)
            && let Ok(regex) = Regex::new(pattern, "i")
        {
            compiled.push((pattern, regex));
        }
        compiled
            .iter_mut()
            .find(|(p, _)| *p == pattern)
            .is_some_and(|(_, regex)| regex.test(name).unwrap_or(false))
    })
}

pub fn is_secret_like_json(name: &str) -> bool {
    matches(JSON_SECRET_BASENAME, name)
}

/// Whether the error only says that the path is not there.
pub fn is_path_gone_error(error: &VaultError) -> bool {
    matches!(error.code(), Some("ENOENT" | "ENOTDIR"))
}

pub fn normalize_vault_rel_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches('/').to_owned()
}

fn is_rooted(path: &str) -> bool {
    node::is_absolute(path) || path.replace('\\', "/").starts_with('/')
}

pub(super) fn escapes(path: &str) -> VaultError {
    VaultError::failed(format!("path escapes vault root: {path}"))
}

pub(super) fn reject_absolute_vault_path(path: &str) -> Result<(), VaultError> {
    if is_rooted(path) {
        return Err(escapes(path));
    }
    Ok(())
}

pub(super) fn is_absolute_vault_path(path: &str) -> bool {
    is_rooted(path)
}

pub fn is_ignored_vault_path(rel_path: &str) -> bool {
    normalize_vault_rel_path(rel_path)
        .split('/')
        .any(|part| IGNORE_DIRS.contains(&part))
}

pub fn lang_for_vault_path(rel_path: &str) -> Option<VaultFileLang> {
    ext_lang(&node::lower_extname(rel_path))
}

pub fn is_secret_like_vault_path(rel_path: &str) -> bool {
    let normalized = normalize_vault_rel_path(rel_path);
    let name = node::basename(&normalized);
    // The file tools' own list of credential files, so both refuse the same ones.
    matches(SECRET_BASENAME, name)
        || is_secret_like_json(name)
        || matches!(is_sensitive_path(&normalized), Ok(true))
}

pub fn is_potentially_indexable_vault_path(rel_path: &str) -> bool {
    if is_ignored_vault_path(rel_path) || is_secret_like_vault_path(rel_path) {
        return false;
    }
    lang_for_vault_path(rel_path).is_some()
}

pub fn is_indexable_vault_path(rel_path: &str, size_bytes: f64) -> bool {
    is_potentially_indexable_vault_path(rel_path) && size_bytes <= MAX_INDEXABLE_FILE_BYTES
}

pub fn validate_safe_vault_write_rel_path(
    rel_path: &str,
    content_bytes: f64,
) -> Result<String, VaultError> {
    reject_absolute_vault_path(rel_path)?;
    let normalized = normalize_vault_rel_path(rel_path);
    // A write path never holds a `..` segment: some writers send it on without resolving it.
    if normalized.split('/').any(|segment| segment == "..") {
        return Err(escapes(rel_path));
    }
    if !is_indexable_vault_path(&normalized, content_bytes) {
        return Err(VaultError::failed(format!(
            "vault path is not allowed: {rel_path}"
        )));
    }
    Ok(normalized)
}

/// Whether the vault's root is the project directory or lies inside it.
pub fn is_vault_inside_project(vault_root: &str, project_path: &str) -> bool {
    is_at_or_inside(
        &canonical_vault_path(project_path),
        &canonical_vault_path(vault_root),
        &NATIVE,
    )
}
