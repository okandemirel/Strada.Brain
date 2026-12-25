//! Wikilinks: a note's authored token resolved to a stored path.

use std::collections::HashMap;

use sb_contracts::AppError;

use super::super::vault_core::VaultCore;

/// Separators normalized, one leading `./` and one leading `/` dropped. Case is kept.
pub(super) fn canonicalize_path(path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = p.strip_prefix("./").unwrap_or(&p);
    p.strip_prefix('/').unwrap_or(p).to_owned()
}

/// `replace(/\.[^.]+$/, '')`.
fn without_extension(key: &str) -> &str {
    match key.rsplit_once('.') {
        Some((stem, extension)) if !extension.is_empty() => stem,
        _ => key,
    }
}

fn base_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Lower-cased name, name without extension, path and path without extension, each to the
/// first file that has it in path order.
fn basename_map(core: &VaultCore) -> Result<HashMap<String, String>, AppError> {
    let mut map = HashMap::new();
    for file in core.store.list_files(None)? {
        let canonical = canonicalize_path(&file.path);
        for key in [
            sb_js::to_lower_case(base_of(&canonical)),
            sb_js::to_lower_case(&canonical),
        ] {
            let stem = without_extension(&key).to_owned();
            map.entry(key).or_insert_with(|| canonical.clone());
            map.entry(stem).or_insert_with(|| canonical.clone());
        }
    }
    Ok(map)
}

/// The stored path a token means, or none.
fn resolve_target(target: &str, map: &HashMap<String, String>) -> Option<String> {
    // The `#heading` anchor is not part of the file.
    let file_part = sb_js::trim(target.split('#').next().unwrap_or(target));
    if file_part.is_empty() {
        return None;
    }
    let canonical = canonicalize_path(file_part);
    map.get(&sb_js::to_lower_case(&canonical))
        .filter(|hit| !hit.is_empty())
        .or_else(|| map.get(&sb_js::to_lower_case(base_of(&canonical))))
        .cloned()
}

/// Resolves every row, after the files of a pass are all in.
pub(super) fn resolve_wikilinks(core: &VaultCore) -> Result<(), AppError> {
    let map = basename_map(core)?;
    for link in core.store.list_wikilinks()? {
        let from_note = canonicalize_path(&link.from_note);
        if !link.resolved {
            if let Some(path) = resolve_target(&link.target, &map).filter(|p| !p.is_empty()) {
                core.store
                    .update_wikilink_target(&from_note, &link.target, &path, &link.target)?;
            }
            continue;
        }
        // Resolved again from the authored token, so that a renamed target re-points it.
        let token = link
            .original_target
            .clone()
            .flatten()
            .unwrap_or_else(|| link.target.clone());
        match resolve_target(&token, &map) {
            Some(path) if !path.is_empty() && path != link.target => {
                core.store
                    .update_wikilink_target(&from_note, &link.target, &path, &token)?;
            }
            _ => {}
        }
    }
    Ok(())
}
