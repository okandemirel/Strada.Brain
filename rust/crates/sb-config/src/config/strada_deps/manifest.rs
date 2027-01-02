//! `package.json` and `Packages/manifest.json`.

use std::io;

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, locale_compare, path, to_lower_case};
use sb_log::node_fs;

use super::DepsHost;
use crate::config::package_checkout::is_incomplete_checkout;

/// `readFileSync(path, "utf-8")`.
pub(super) fn read_text(host: &DepsHost, file: &str) -> io::Result<String> {
    let bytes = std::fs::read(sb_log::node_fs::named(&host.fs(file)))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What the `package.json` holds; `None` where it cannot be read or parsed.
pub(super) fn read_package_metadata(host: &DepsHost, file: &str) -> Option<Value> {
    json::parse(&read_text(host, file).ok()?).ok()
}

pub(super) fn has_name(metadata: &Value, name: &str) -> bool {
    metadata
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|found| *found == name)
}

/// `metadata.version ?? null`.
pub(super) fn version_of(metadata: &Value) -> Value {
    match metadata.get("version") {
        None | Some(Value::Undefined) => Value::Null,
        Some(version) => version.clone(),
    }
}

pub(super) fn read_package_version(host: &DepsHost, package: &str) -> Value {
    read_package_metadata(host, &path::join(&[package, "package.json"]))
        .map_or(Value::Null, |metadata| version_of(&metadata))
}

/// The manifest dependency on a package.
#[derive(Default)]
pub(super) struct ManifestRef {
    pub installed: bool,
    /// The package a `file:` reference resolves to; `None` for a git or registry dependency.
    pub path: Option<JsString>,
    pub incomplete: Option<JsString>,
}

/// `resolvePath(base, reference)`, which keeps the halves of surrogate pairs that a JSON escape
/// left alone: each stands aside as a character of the private use area while the path is made.
fn resolve_reference(host: &DepsHost, base: &str, reference: &JsString) -> JsString {
    if let Some(text) = reference.to_utf8() {
        return JsString::from(host.resolve(&[base, &text]));
    }
    let taken = format!("{base}{}{}", host.cwd, reference.to_string_lossy());
    let mut spare = ('\u{e000}'..='\u{f8ff}').filter(|c| !taken.contains(*c));
    let mut aside: Vec<(char, u16)> = Vec::new();
    let text: String = char::decode_utf16(reference.units().iter().copied())
        .map(|unit| match unit {
            Ok(c) => c,
            Err(lone) => spare.next().map_or(char::REPLACEMENT_CHARACTER, |c| {
                aside.push((c, lone.unpaired_surrogate()));
                c
            }),
        })
        .collect();
    let mut units = Vec::new();
    for c in host.resolve(&[base, &text]).chars() {
        match aside.iter().find(|(stand_in, _)| *stand_in == c) {
            Some((_, lone)) => units.push(*lone),
            None => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
        }
    }
    JsString::from_units(units)
}

/// The manifest dependency on one of `names`, judged the way Unity resolves it.
pub(super) fn check_manifest(host: &DepsHost, packages_dir: &str, names: &[&str]) -> ManifestRef {
    let file = path::join(&[packages_dir, "manifest.json"]);
    let parsed = read_text(host, &file)
        .ok()
        .and_then(|text| json::parse(&text).ok());
    let Some(dependencies) = parsed
        .as_ref()
        .and_then(|manifest| manifest.get("dependencies")?.as_object())
    else {
        return ManifestRef::default();
    };

    let wanted: Vec<String> = names.iter().map(|name| to_lower_case(name)).collect();
    for (key, value) in dependencies.iter() {
        let lower = to_lower_case(&key.to_string_lossy());
        let Some(value) = value.as_str().filter(|_| wanted.contains(&lower)) else {
            continue;
        };
        let prefix: Vec<u16> = "file:".encode_utf16().collect();
        let Some(reference) = value.units().strip_prefix(prefix.as_slice()) else {
            return ManifestRef {
                installed: true,
                ..ManifestRef::default()
            };
        };
        let target = resolve_reference(
            host,
            packages_dir,
            &JsString::from_units(reference.to_vec()),
        );
        let shown = target.to_string_lossy();
        let incomplete = |why: &str| {
            let mut text = JsString::from("Packages/manifest.json points ");
            text.push(key);
            text.push_str(" at ");
            text.push(&target);
            text.push_str(why);
            ManifestRef {
                incomplete: Some(text),
                ..ManifestRef::default()
            }
        };
        return match std::fs::metadata(sb_log::node_fs::named(&host.fs(&shown))) {
            // A tarball is a file; a directory must be a package.
            Ok(found) if found.is_file() => ManifestRef {
                installed: true,
                ..ManifestRef::default()
            },
            Ok(_) if !is_incomplete_checkout(&shown, |p| host.exists(p)) => ManifestRef {
                installed: true,
                path: Some(target),
                incomplete: None,
            },
            Ok(_) => incomplete(", which holds no package.json"),
            Err(_) => incomplete(", which does not exist"),
        };
    }
    ManifestRef::default()
}

/// `{ ...value }`: a string spreads into its units, an array into its items.
fn spread(value: Option<&Value>) -> Vec<(JsString, Value)> {
    let indexed = |items: Vec<Value>| {
        items
            .into_iter()
            .enumerate()
            .map(|(at, item)| (JsString::from(at.to_string()), item))
            .collect()
    };
    match value {
        Some(Value::Object(object)) => object
            .iter()
            .map(|(key, item)| (key.clone(), item.clone()))
            .collect(),
        Some(Value::Array(items)) => indexed(items.clone()),
        Some(Value::String(text)) => indexed(
            text.units()
                .iter()
                .map(|unit| Value::from(JsString::from_units(vec![*unit])))
                .collect(),
        ),
        _ => Vec::new(),
    }
}

/// Puts `name` into the manifest's dependencies and writes them back sorted. The error is the
/// original's message.
pub(super) fn update_unity_manifest_dependency(
    host: &DepsHost,
    file: &str,
    name: &str,
    reference: &str,
) -> Result<(), String> {
    let given = host.fs(file);
    let path = sb_log::node_fs::named(&given);
    let parsed = std::fs::File::open(&path)
        .map_err(|e| {
            // Windows refuses to open a folder; Node opens it and fails on the read.
            if cfg!(windows) && path.is_dir() {
                return "EISDIR: illegal operation on a directory, read".to_owned();
            }
            let at = format!("open '{file}'");
            format!("{}, {}", node_fs::reason(&e), node_fs::call(&at))
        })
        .and_then(|mut opened| {
            let mut bytes = Vec::new();
            io::Read::read_to_end(&mut opened, &mut bytes)
                .map_err(|e| format!("{}, read", node_fs::reason(&e)))?;
            json::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| e.message)
        })?;
    if matches!(parsed, Value::Null) {
        return Err("Cannot read properties of null (reading 'dependencies')".to_owned());
    }

    let mut dependencies = Object::new();
    for (key, value) in spread(parsed.get("dependencies")) {
        dependencies.insert(key, value);
    }
    dependencies.insert(name, Value::from(reference));
    let mut entries: Vec<(&JsString, &Value)> = dependencies.iter().collect();
    entries.sort_by(|a, b| locale_compare(&a.0.to_string_lossy(), &b.0.to_string_lossy()));
    let mut sorted = Object::new();
    for (key, value) in entries {
        sorted.insert(key.clone(), value.clone());
    }

    let mut next = Object::new();
    for (key, value) in spread(Some(&parsed)) {
        next.insert(key, value);
    }
    next.insert("dependencies", Value::Object(sorted));
    let mut text = json::stringify_pretty(&Value::Object(next), "  ").map_err(|e| e.message)?;
    text.push('\n');
    std::fs::write(sb_log::node_fs::named(&host.fs(file)), text).map_err(|e| {
        let at = format!("open '{file}'");
        format!("{}, {}", node_fs::reason(&e), node_fs::call(&at))
    })
}
