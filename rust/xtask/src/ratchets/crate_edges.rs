//! The modules and imports of the Rust tree's repo map: its crates and their Cargo dependencies.

use std::collections::BTreeMap;
use std::path::Path;

use super::repo_map::Scan;
use crate::support::Result;

/// The crates under `rust/crates/` named `sb-*`, and the crates each one's `[dependencies]`
/// (and `[build-dependencies]`) name: a dev-dependency serves tests, which are no edge.
pub fn scan_crates(root: &Path) -> Result<Scan> {
    let crates = root.join("rust/crates");
    let mut modules: Vec<String> = std::fs::read_dir(&crates)
        .map_err(|e| crate::support::fs_failure(&e, "scandir", &crates))?
        .filter_map(std::result::Result::ok)
        .filter(|e| e.path().join("Cargo.toml").is_file())
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("sb-")
                .map(str::to_owned)
        })
        .collect();
    modules.sort_by(|a, b| sb_js::cmp16(a, b));
    let mut scan = Scan {
        modules: modules.clone(),
        edges: BTreeMap::new(),
    };
    for module in &modules {
        let manifest = format!("rust/crates/sb-{module}/Cargo.toml");
        let source = crate::support::read_text(&root.join(&manifest))?;
        let mut edges: Vec<(String, String)> = Vec::new();
        let mut table = String::new();
        for line in source.lines() {
            let line = line.trim();
            let header = line.starts_with('[');
            if header {
                table = line.split(']').next().unwrap_or(line).to_owned();
            }
            let named = if table.contains("dev-dependencies") {
                None
            } else if header {
                // `[dependencies.sb-x]`
                table
                    .split_once("dependencies.")
                    .map(|(_, name)| name.to_owned())
            } else if table.ends_with("dependencies") {
                // `sb-x = …`, or `y = { package = "sb-x" }`
                line.split_once("package = ")
                    .filter(|_| !line.starts_with('#'))
                    .map(|(_, name)| name.to_owned())
                    .or_else(|| Some(line.to_owned()))
            } else {
                None
            };
            let Some(to) = named.as_deref().and_then(|n| {
                let name = n.trim_start_matches(['"', '\'']).strip_prefix("sb-")?;
                let end = |c: char| !c.is_ascii_alphanumeric() && c != '-';
                name.split(end).next().map(str::to_owned)
            }) else {
                continue;
            };
            if to != *module && modules.contains(&to) && !edges.iter().any(|(m, _)| *m == to) {
                edges.push((to.clone(), format!("{manifest} depends on \"sb-{to}\"")));
            }
        }
        scan.edges.insert(module.clone(), edges);
    }
    Ok(scan)
}
