//! `src/security/framework-package-path.ts`: where a Unity project keeps a Strada framework
//! package, and what agents may not write there or in its manifest.

use std::collections::HashMap;
use std::future::ready;

use sb_js::{JsError, Regex, cmp16, path, to_lower_case};

use super::user_authorized_paths::current_dir;
use crate::re::{fixed, test};

fixed!(
    FRAMEWORK_PACKAGE_ROOT,
    r"^(?:packages\/submodules\/strada\.[^/]+|packages\/(?:com\.)?strada\.[^/]+|assets\/strada\.mcp(?:\.meta)?)(?:\/|$)",
    "i"
);
fixed!(PACKAGE_SEGMENT, r"^(?:com\.)?strada\.", "i");
fixed!(META_SUFFIX, r"\.meta$", "i");
fixed!(MANIFEST, r"^packages\/manifest\.json$", "i");

/// `posix.normalize` of the backslash-free spelling.
fn spelled(project_relative: &str) -> String {
    path::posix::normalize(&project_relative.replace('\\', "/"))
}

fn without_dot(spelled: &str) -> &str {
    spelled.strip_prefix("./").unwrap_or(spelled)
}

/// Whether a project-relative path is, or lies inside, a framework package, in any letter
/// case. A path that leaves the project is not one.
pub fn is_framework_package_path(project_relative: &str) -> Result<bool, JsError> {
    let spelled = spelled(project_relative);
    if spelled == "." || spelled == ".." || spelled.starts_with("../") || spelled.starts_with('/') {
        return Ok(false);
    }
    test(&FRAMEWORK_PACKAGE_ROOT, without_dot(&spelled))
}

/// The refusal for a write into a framework package, naming the package.
pub fn framework_package_write_refusal(project_relative: &str) -> Result<Option<String>, JsError> {
    if !is_framework_package_path(project_relative)? {
        return Ok(None);
    }
    let whole = spelled(project_relative);
    let spelled = without_dot(&whole);
    let mut pkg = "a Strada package";
    for segment in spelled.split('/') {
        if test(&PACKAGE_SEGMENT, segment)? {
            pkg = segment;
            break;
        }
    }
    let meta = META_SUFFIX.clone().try_test(&crate::re::units(pkg))?;
    // The suffix is five ASCII letters in either case.
    let name = match meta {
        true => sb_js::slice16(pkg, 0, Some(-5)).into_owned(),
        false => pkg.to_owned(),
    };
    Ok(Some(format!(
        "{spelled} is inside the {name} framework package, which agents do not write: it is \
         upstream's code, vendored at a recorded commit. Read it freely; put the change in the game's own code \
         (Assets/...), and report what the framework is missing instead of patching it."
    )))
}

/// Whether a project-relative path is the project's Packages/manifest.json, by any spelling.
pub fn is_unity_manifest_path(project_relative: &str) -> Result<bool, JsError> {
    test(&MANIFEST, without_dot(&spelled(project_relative)))
}

/// The Strada package lines of a manifest's text, by lower-cased name. Read as text, so a
/// manifest a write left unparseable still says which lines it carries.
fn strada_manifest_lines(text: Option<&str>) -> Result<HashMap<String, String>, JsError> {
    let re = Regex::new(r#""((?:com\.)?strada\.[^"\\/]+)"\s*:\s*"([^"\\]*)""#, "gi")?;
    let mut lines = HashMap::new();
    for found in re.match_all(text.unwrap_or_default())? {
        let group = |i: usize| found.groups.get(i).cloned().flatten().unwrap_or_default();
        lines.insert(to_lower_case(&group(1)), group(2));
    }
    Ok(lines)
}

/// The refusal for a change that adds, repoints or removes a Strada package line.
pub fn strada_manifest_change_refusal(
    before: Option<&str>,
    after: Option<&str>,
) -> Result<Option<String>, JsError> {
    let was = strada_manifest_lines(before)?;
    let now = strada_manifest_lines(after)?;
    let mut changed: Vec<&String> = was
        .keys()
        .chain(now.keys().filter(|name| !was.contains_key(*name)))
        .filter(|name| was.get(*name) != now.get(*name))
        .collect();
    if changed.is_empty() {
        return Ok(None);
    }
    changed.sort_by(|a, b| cmp16(a, b));
    let what: Vec<String> = changed
        .into_iter()
        .map(|name| {
            let verb = if !was.contains_key(name) {
                "adds"
            } else if !now.contains_key(name) {
                "removes"
            } else {
                "repoints"
            };
            format!("{verb} \"{name}\"")
        })
        .collect();
    let what = what.join(", ");
    Ok(Some(format!(
        "Packages/manifest.json: this change {what}, and agents do not change the Strada package lines. \
         Strada's dependency installer adds a Strada package and its manifest line together, when the operator \
         allows it; a line on its own points Unity at a package that is not there, and the project stops \
         resolving its packages. Keep those lines as they are; if the task needs a Strada package that is not \
         installed, say so in your result so the operator can install it."
    )))
}

/// Whether `full_path` (validatePath's real path) is the project's manifest, by the spelled or
/// the real form of the project root.
pub fn is_project_manifest(project_root: &str, full_path: &str) -> Result<bool, JsError> {
    let mut roots = vec![path::resolve(&[project_root], current_dir)];
    // A root that cannot be resolved is judged in its spelled form.
    if let Ok(real) = sb_log::node_fs::canonicalize(project_root) {
        roots.push(real.to_string_lossy().into_owned());
    }
    for root in roots {
        if is_unity_manifest_path(&path::relative(&root, full_path, current_dir))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The same refusal for a file tool that leaves `after` at `full_path` (`None` for a delete).
/// The current text is read unless the caller holds it.
pub async fn manifest_write_refusal(
    project_root: &str,
    full_path: &str,
    after: Option<&str>,
    before: Option<&str>,
) -> Result<Option<String>, JsError> {
    if !is_project_manifest(project_root, full_path)? {
        return Ok(None);
    }
    let read;
    let current = match before {
        Some(before) => Some(before),
        None => {
            read = ready(
                std::fs::read(sb_log::node_fs::named(full_path))
                    .ok()
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            )
            .await;
            read.as_deref()
        }
    };
    strada_manifest_change_refusal(current, after)
}
