//! `scripts/release/verify-installed-shrinkwrap.mjs`: did a registry install honour the
//! npm-shrinkwrap.json the package shipped?

use sb_js::json::{Value, truthy};

use crate::support::{Ctx, Result, entries, present, property, read_json, string_of};

#[derive(Debug, PartialEq, Eq)]
pub struct Comparison {
    pub checked: usize,
    pub problems: Vec<String>,
}

/// Compares an installed tree with the shrinkwrap it shipped. `installed` gives the version at
/// `<dir>/<location>`, `None` when absent.
pub fn compare_install_to_shrinkwrap(
    shrinkwrap: &Value,
    mut installed: impl FnMut(&str) -> Option<String>,
) -> Result<Comparison> {
    let mut problems = Vec::new();
    let mut checked = 0;
    let packages = present(property(shrinkwrap, "packages")?);
    for (location, entry) in packages.map(entries).unwrap_or_default() {
        if location.is_empty() {
            continue;
        }
        let flag = |key: &str| entry.get(key).is_some_and(truthy);
        property(&entry, "dev")?;
        if flag("dev") || flag("link") || !flag("version") {
            continue;
        }
        let pinned = string_of(entry.get("version"));
        let Some(found) = installed(&location) else {
            if !flag("optional") && !flag("devOptional") {
                problems.push(format!(
                    "{location}: missing (the shrinkwrap pins {pinned})"
                ));
            }
            continue;
        };
        checked += 1;
        let same = entry
            .get("version")
            .and_then(Value::as_str)
            .is_some_and(|v| v.to_string_lossy() == found);
        if !same {
            problems.push(format!(
                "{location}: installed {found}, the shrinkwrap pins {pinned}"
            ));
        }
    }
    Ok(Comparison { checked, problems })
}

fn join(parts: &[&str]) -> String {
    sb_js::path::join(parts)
}

/// The command: the one argument is the installed package's directory, read from the current one.
pub fn main(ctx: &mut Ctx<'_>, args: &[String]) -> Result<i32> {
    let Some(dir) = args.first().filter(|d| !d.is_empty()) else {
        ctx.error("usage: verify-installed-shrinkwrap.mjs <installed package dir>");
        return Ok(2);
    };
    let shown = join(&[dir, "npm-shrinkwrap.json"]);
    let cwd = ctx.cwd.clone();
    if !sb_log::node_fs::exists(cwd.join(&shown)) {
        ctx.error(&format!(
            "{shown} does not exist: the published package carries no shrinkwrap, so its overrides were dropped."
        ));
        return Ok(1);
    }
    let shrinkwrap = read_json(&cwd.join(&shown))?;
    let comparison = compare_install_to_shrinkwrap(&shrinkwrap, |location| {
        let file = cwd.join(join(&[dir, location, "package.json"]));
        let parsed = read_json(&file).ok()?;
        parsed
            .get("version")
            .and_then(Value::as_str)
            .map(sb_js::JsString::to_string_lossy)
    })?;
    if comparison.checked == 0 {
        ctx.error(&format!(
            "No shrinkwrap entry was found installed under {dir}: nothing was compared."
        ));
        return Ok(1);
    }
    if !comparison.problems.is_empty() {
        ctx.error(&format!(
            "The installed tree differs from the shipped shrinkwrap in {} place(s):",
            comparison.problems.len()
        ));
        for problem in comparison.problems.iter().take(50) {
            ctx.error(&format!("  {problem}"));
        }
        return Ok(1);
    }
    ctx.log(&format!(
        "The installed tree matches the shipped shrinkwrap ({} packages compared).",
        comparison.checked
    ));
    Ok(0)
}
