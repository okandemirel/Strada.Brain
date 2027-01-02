//! `scripts/ci/check-publish-lock.mjs`: refuses a publish whose `overrides` the published package
//! would silently drop.

use sb_js::json::Value;

use crate::support::{Ctx, Result, entries, present, property, read_json, string_of};

/// `a !== b` for two values parsed from different texts.
fn differs(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(Value::Null), Some(Value::Null)) => false,
        (Some(Value::Bool(a)), Some(Value::Bool(b))) => a != b,
        (Some(Value::Number(a)), Some(Value::Number(b))) => a != b,
        (Some(Value::String(a)), Some(Value::String(b))) => a != b,
        _ => true,
    }
}

/// `Ok(None)` when the publish may go ahead, otherwise why not. `shrinkwrap` is `None` when the
/// file is absent.
pub fn check_publish_lock(package: &Value, shrinkwrap: Option<&Value>) -> Result<Option<String>> {
    let overrides: Vec<String> = present(property(package, "overrides")?)
        .map(entries)
        .unwrap_or_default()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    if overrides.is_empty() {
        return Ok(None);
    }
    let Some(shrinkwrap) = shrinkwrap.filter(|s| !matches!(s, Value::Null)) else {
        return Ok(Some(format!(
            "package.json has overrides ({}) that npm does not apply to a published package's \
             dependencies. Run `npm shrinkwrap` (it turns the overrides-resolved package-lock.json into \
             npm-shrinkwrap.json, which ships with the package) and publish again.",
            overrides.join(", ")
        )));
    };
    let (name, version) = (shrinkwrap.get("name"), shrinkwrap.get("version"));
    if differs(name, package.get("name")) || differs(version, package.get("version")) {
        return Ok(Some(format!(
            "npm-shrinkwrap.json is for {}@{}, not {}@{}: it is stale. Regenerate it with \
             `npm shrinkwrap` and publish again.",
            string_of(name),
            string_of(version),
            string_of(package.get("name")),
            string_of(package.get("version")),
        )));
    }
    Ok(None)
}

pub fn main(ctx: &mut Ctx<'_>) -> Result<i32> {
    let package = read_json(&ctx.root.join("package.json"))?;
    let lock = ctx.root.join("npm-shrinkwrap.json");
    let shrinkwrap = if sb_log::node_fs::exists(&lock) {
        Some(read_json(&lock)?)
    } else {
        None
    };
    match check_publish_lock(&package, shrinkwrap.as_ref())? {
        None => Ok(0),
        Some(message) => {
            ctx.error(&format!("check-publish-lock: {message}"));
            Ok(1)
        }
    }
}
