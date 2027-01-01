//! `common/web-static-dir.ts`: which directory holds the built web portal.

use sb_js::path;

use crate::config::package_checkout::exists_sync;

/// True when `dir` contains a built portal (`index.html` and `assets/*.js|*.css`).
pub fn dir_has_built_assets(dir: &str) -> bool {
    let assets = path::join(&[dir, "assets"]);
    if !exists_sync(&path::join(&[dir, "index.html"])) || !exists_sync(&assets) {
        return false;
    }
    // `readdirSync` lists the whole directory before the first name is looked at.
    let Ok(entries) = std::fs::read_dir(sb_log::node_fs::named(&assets))
        .and_then(|entries| entries.collect::<std::io::Result<Vec<_>>>())
    else {
        return false;
    };
    entries.iter().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.ends_with(".js") || name.ends_with(".css")
    })
}

/// The first candidate that holds a built portal; the first candidate when none does.
pub fn resolve_web_static_dir(candidates: &[String]) -> String {
    candidates
        .iter()
        .find(|candidate| dir_has_built_assets(candidate))
        .or_else(|| candidates.first())
        .cloned()
        .unwrap_or_default()
}
