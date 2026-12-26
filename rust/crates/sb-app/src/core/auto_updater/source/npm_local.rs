//! What a checkout's `node_modules` lack, and installing it.

use sb_js::json::Value;
use sb_js::path;
use sb_rt::{Task, start};

use crate::core::auto_updater::js;
use crate::core::auto_updater::{AutoUpdater, UpdateError};

/// The keys `{...value}` copies: an object's own, the indices of an array or a text.
fn spread_keys(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Object(o)) => o.keys().map(|k| k.to_string_lossy()).collect(),
        Some(Value::Array(items)) => (0..items.len()).map(|i| i.to_string()).collect(),
        Some(Value::String(s)) => (0..s.len()).map(|i| i.to_string()).collect(),
        _ => Vec::new(),
    }
}

fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(key))
}

/// Whether `dir`'s `node_modules` holds what its manifests ask for, judged against the hidden
/// lockfile npm leaves in it. Optional packages may be missing.
pub(crate) fn dependencies_installed(dir: &str) -> bool {
    let packages = |file: &str| js::read_json(file).and_then(|v| member(&v, "packages").cloned());
    let installed = packages(&path::join(&[dir, "node_modules", ".package-lock.json"]));
    let wanted = packages(&path::join(&[dir, "package-lock.json"]));
    let (Some(installed), Some(wanted)) = (installed, wanted) else {
        return false;
    };
    if !js::truthy(Some(&installed)) || !js::truthy(Some(&wanted)) {
        return false;
    }
    if let Some(wanted) = wanted.as_object() {
        for (key, want) in wanted.iter() {
            let key = key.to_string_lossy();
            if !key.starts_with("node_modules/") || !js::truthy(Some(want)) {
                continue;
            }
            let have = member(&installed, &key).filter(|h| js::truthy(Some(h)));
            let stale = match have {
                Some(have) => !js::strict_equals(member(have, "version"), member(want, "version")),
                None => !js::truthy(member(want, "optional")),
            };
            if stale {
                return false;
            }
        }
    }
    // A dependency added to package.json without its lockfile is in neither.
    let manifest = js::read_json(&path::join(&[dir, "package.json"]));
    let names = ["dependencies", "devDependencies"]
        .iter()
        .flat_map(|key| spread_keys(manifest.as_ref().and_then(|m| member(m, key))));
    names
        .collect::<Vec<_>>()
        .iter()
        .all(|name| member(&installed, &format!("node_modules/{name}")).is_some())
}

impl AutoUpdater {
    /// The packages (the root, and web-portal with its own lockfile) that lag their manifests.
    pub(crate) fn packages_needing_install(&self) -> Vec<String> {
        let root = self.get_install_root();
        let portal = path::join(&[root, "web-portal"]);
        let mut packages = vec![root.to_owned()];
        if std::path::Path::new(&path::join(&[&portal, "package.json"])).exists() {
            packages.push(portal);
        }
        packages.retain(|dir| !dependencies_installed(dir));
        packages
    }

    pub(crate) fn install_project_dependencies(
        &self,
        packages: Vec<String>,
    ) -> Task<Result<(), UpdateError>> {
        let me = self.clone();
        start(async move {
            for dir in packages {
                me.run_command("npm", &["install"], me.step_timeout_ms(), Some(&dir))
                    .await?;
            }
            Ok(())
        })
    }

    pub(crate) fn is_strada_install_root(&self, candidate_root: &str) -> bool {
        let pkg = js::read_json(&path::join(&[candidate_root, "package.json"]));
        pkg.as_ref()
            .and_then(|p| member(p, "name"))
            .and_then(Value::as_str)
            .is_some_and(|name| *name == "strada-brain")
    }
}
