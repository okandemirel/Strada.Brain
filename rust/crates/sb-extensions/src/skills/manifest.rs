//! The manifest of a skill, built from its frontmatter and read back from it.
//!
//! The typed members of [`SkillManifest`] hold what they can; `read_from` holds the values as the
//! frontmatter had them, which is what the gates, the dependency lists and the tool loader see.

use sb_contracts::skills::types::{SkillInject, SkillManifest, SkillRequirements};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::frontmatter_parser::ParsedFrontmatter;

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
            .collect()
    })
}

fn requirements(value: &Value) -> SkillRequirements {
    let list = |key: &str| value.get(key).and_then(strings);
    SkillRequirements {
        bins: list("bins"),
        env: list("env"),
        config: list("config"),
        skills: list("skills"),
    }
}

/// The optional members of a manifest, as both load paths take them from frontmatter.
/// `homepage` and `requires` are the boot loader's alone.
pub(crate) fn manifest_from(
    front: &ParsedFrontmatter,
    name: String,
    version: String,
    description: JsString,
    boot: bool,
) -> SkillManifest {
    let mut read_from = front.data.clone();
    let text = |key: &str| front.get(key).and_then(Value::as_str).cloned();
    let requires = front
        .get("requires")
        .filter(|v| matches!(v, Value::Object(_) | Value::Array(_)));
    let capabilities = front.get("capabilities").filter(|v| v.as_array().is_some());
    read_from.remove("requires");
    read_from.remove("capabilities");
    if let Some(requires) = requires.filter(|_| boot) {
        read_from.insert("requires", requires.clone());
    }
    if let Some(capabilities) = capabilities {
        read_from.insert("capabilities", capabilities.clone());
    }
    let inject = match text("inject").map(|s| s.to_string_lossy()).as_deref() {
        Some(word @ ("always" | "on-mention")) => Some(SkillInject::from(word)),
        _ => None,
    };
    SkillManifest {
        name,
        version,
        description,
        author: text("author"),
        homepage: text("homepage")
            .filter(|_| boot)
            .map(|s| s.to_string_lossy()),
        requires: requires.filter(|_| boot).map(requirements),
        capabilities: capabilities.and_then(strings),
        inject,
        triggers: front
            .get("triggers")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(|v| v.as_str().cloned()).collect()),
        read_from,
    }
}

/// `manifest.requires`, as written.
pub fn raw_requires(manifest: &SkillManifest) -> Option<Value> {
    if let Some(value) = manifest.read_from.get("requires") {
        return Some(value.clone());
    }
    let requires = manifest.requires.as_ref()?;
    let mut object = Object::new();
    let lists = [
        ("bins", &requires.bins),
        ("env", &requires.env),
        ("config", &requires.config),
        ("skills", &requires.skills),
    ];
    for (key, list) in lists {
        if let Some(list) = list {
            object.insert(
                key,
                list.iter()
                    .map(|s| Value::from(s.as_str()))
                    .collect::<Vec<_>>(),
            );
        }
    }
    Some(Value::Object(object))
}

/// `manifest.requires?.skills`.
pub fn raw_skill_dependencies(manifest: &SkillManifest) -> Option<Value> {
    raw_requires(manifest)?.get("skills").cloned()
}

/// `manifest.capabilities ?? []`, as written.
pub fn raw_capabilities(manifest: &SkillManifest) -> Vec<Value> {
    match manifest.read_from.get("capabilities") {
        Some(Value::Array(items)) => items.clone(),
        _ => manifest
            .capabilities
            .iter()
            .flatten()
            .map(|s| Value::from(s.as_str()))
            .collect(),
    }
}

/// The manifest with its `inject` request dropped, so that the on-mention default applies.
pub(crate) fn without_inject_always(manifest: &SkillManifest) -> SkillManifest {
    let mut rest = manifest.clone();
    rest.inject = None;
    rest.read_from.remove("inject");
    rest
}

/// `requires` without the `skills` gate, which `load_all` measures itself.
pub(crate) fn without_skills_gate(requires: Option<Value>) -> Option<Value> {
    match &requires {
        Some(Value::Object(object)) => {
            let mut rest = object.clone();
            rest.remove("skills");
            Some(Value::Object(rest))
        }
        _ => requires,
    }
}
