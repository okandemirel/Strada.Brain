//! `rag/docs/version-tagger.ts`: the installed Strada packages and their versions, which tag the
//! documentation embeddings.

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::rag::docs::doc_rag_interface::PackageRoot;
use sb_js::DepthGuard;
use sb_js::json::{self, Value};

use crate::rag::fsx;

/// `${value}`; nothing where that throws.
fn text_of(value: &Value) -> Option<String> {
    sb_js::template_string(value, &mut DepthGuard::new(3000)).ok()
}

fn root(name: &str, path: String, version: Option<String>) -> PackageRoot {
    let version = version
        .or_else(|| read_package_version(&path))
        .unwrap_or_else(|| "0.0.0".to_owned());
    PackageRoot {
        name: name.to_owned(),
        path,
        version,
    }
}

/// The installed framework packages and their versions.
pub fn discover_package_roots(deps: &StradaDepsStatus) -> Vec<PackageRoot> {
    let mut roots = Vec::new();
    let held = |path: &Option<sb_js::JsString>| {
        path.as_ref()
            .filter(|p| !p.is_empty())
            .map(|p| p.to_string_lossy())
    };
    if deps.core_installed
        && let Some(path) = held(&deps.core_path)
    {
        roots.push(root("strada.core", path, None));
    }
    if deps.modules_installed
        && let Some(path) = held(&deps.modules_path)
    {
        roots.push(root("strada.modules", path, None));
    }
    if deps.mcp_installed
        && let Some(path) = deps.mcp_path.clone().filter(|p| !p.is_empty())
    {
        let stated = (!matches!(deps.mcp_version, Value::Null | Value::Undefined))
            .then(|| text_of(&deps.mcp_version))
            .flatten();
        roots.push(root("strada.mcp", path, stated));
    }
    roots
}

/// The `version` of the `package.json` at the root, for npm and Unity packages alike.
pub fn read_package_version(package_path: &str) -> Option<String> {
    let file = fsx::join(&[package_path, "package.json"]);
    if !fsx::exists(&file) {
        return None;
    }
    let parsed = json::parse(&fsx::read_text(&file).ok()?).ok()?;
    match parsed.get("version")? {
        Value::Null => None,
        version => text_of(version),
    }
}
