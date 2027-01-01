//! The values of a fixture, read and written.

#![allow(dead_code, clippy::unwrap_used)]

use sb_contracts::AppError;
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolInventoryEntry, ToolMetadata};
use sb_js::json::{Value, parse, stringify};
use sb_toolset::core::tool_registry::PartialToolMetadata;

pub fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static ABSENT: Value = Value::Undefined;
    value
        .as_object()
        .and_then(|o| o.get(key))
        .unwrap_or(&ABSENT)
}

pub fn flag(value: &Value, key: &str) -> Option<bool> {
    member(value, key).as_bool()
}

pub fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

pub fn items(value: &Value) -> Vec<Value> {
    value.as_array().map(<[Value]>::to_vec).unwrap_or_default()
}

pub fn present(entries: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?)))
            .collect(),
    )
}

pub fn strings(list: impl IntoIterator<Item = String>) -> Value {
    Value::from(
        list.into_iter()
            .map(|s| Value::from(s.as_str()))
            .collect::<Vec<_>>(),
    )
}

pub fn or_null(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Null, Into::into)
}

pub fn masked(value: &Value, root: &str, temp: &str) -> Value {
    parse(&named(&stringify(value).unwrap(), root, temp)).unwrap()
}

/// `record.ts`'s `mask`: also as the folders stand in JSON and in JSON inside JSON, where Windows'
/// separator is escaped.
pub fn named(text: &str, root: &str, temp: &str) -> String {
    let escaped = |s: &str| {
        let out = stringify(&Value::from(s)).unwrap();
        out.trim_start_matches('"').trim_end_matches('"').to_owned()
    };
    [(root, "<root>"), (temp, "<temp>")]
        .into_iter()
        .fold(text.to_owned(), |text, (path, name)| {
            let once = escaped(path);
            let twice = escaped(&once);
            [escaped(&twice), twice, once, path.to_owned()]
                .iter()
                .fold(text, |text, spelling| text.replace(spelling, name))
        })
}

pub fn failure(error: &AppError) -> Value {
    present(vec![
        ("name", Some(error.name.as_str().into())),
        ("message", Some(error.message.as_str().into())),
    ])
}

pub fn metadata_members(m: &ToolMetadata) -> Vec<(&'static str, Option<Value>)> {
    let dependencies = m.dependencies.clone().map(strings);
    vec![
        ("name", Some(m.name.as_str().into())),
        ("description", Some(m.description.as_str().into())),
        ("category", Some(m.category.as_str().into())),
        ("dangerous", Some(m.dangerous.into())),
        ("requiresConfirmation", Some(m.requires_confirmation.into())),
        ("readOnly", Some(m.read_only.into())),
        ("readOnlyInferred", m.read_only_inferred.map(Value::from)),
        ("dependencies", dependencies),
        ("controlPlaneOnly", m.control_plane_only.map(Value::from)),
        ("requiresBridge", m.requires_bridge.map(Value::from)),
        ("installed", m.installed.map(Value::from)),
        ("available", m.available.map(Value::from)),
        (
            "availabilityReason",
            m.availability_reason.as_deref().map(Value::from),
        ),
    ]
}

pub fn metadata_value(m: &ToolMetadata) -> Value {
    present(metadata_members(m))
}

pub fn entry_value(entry: &ToolInventoryEntry) -> Value {
    let mut members = metadata_members(&entry.metadata);
    members.push(("type", Some(entry.r#type.as_str().into())));
    present(members)
}

pub fn partial_of(value: &Value) -> Option<PartialToolMetadata> {
    value.as_object()?;
    Some(PartialToolMetadata {
        name: None,
        description: None,
        category: member(value, "category")
            .as_str()
            .map(|c| ToolCategory::parse(&c.to_string_lossy()).unwrap()),
        dangerous: flag(value, "dangerous"),
        requires_confirmation: flag(value, "requiresConfirmation"),
        read_only: flag(value, "readOnly"),
        read_only_inferred: flag(value, "readOnlyInferred"),
        dependencies: member(value, "dependencies")
            .as_array()
            .map(|a| a.iter().map(text).collect()),
        control_plane_only: flag(value, "controlPlaneOnly"),
        requires_bridge: flag(value, "requiresBridge"),
        installed: flag(value, "installed"),
        available: flag(value, "available"),
        availability_reason: member(value, "availabilityReason")
            .as_str()
            .map(|s| s.to_string_lossy()),
    })
}
