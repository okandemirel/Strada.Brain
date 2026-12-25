//! The Strada.Core anti-patterns.

use sb_js::JsString;

use super::{Checked, say};
use crate::intelligence::code_quality::report::{IssueCategory, IssueSeverity};
use crate::intelligence::csharp_deep_parser::{
    deep_implements, deep_inherits_from, get_fields, get_structs,
};
use crate::intelligence::text::strip_angles;

const MODULE_SYSTEM_LIMIT: usize = 10;

/// Types an unmanaged ECS component cannot hold.
const REFERENCE_TYPES: [&str; 7] = [
    "string",
    "object",
    "List",
    "Dictionary",
    "Array",
    "Action",
    "Func",
];

fn starts(name: &JsString, with: &str) -> bool {
    name.units()
        .starts_with(&with.encode_utf16().collect::<Vec<_>>())
}

fn ends(name: &JsString, with: &str) -> bool {
    name.units()
        .ends_with(&with.encode_utf16().collect::<Vec<_>>())
}

/// `content.match(new RegExp(word, "g")).length`, for a word that cannot overlap itself.
fn occurrences(content: &[u16], word: &str) -> usize {
    let word: Vec<u16> = word.encode_utf16().collect();
    content.windows(word.len()).filter(|w| *w == word).count()
}

pub(super) fn anti_patterns(checked: &mut Checked<'_>) {
    component_reference_types(checked);
    systems_without_query(checked);
    modules_with_too_many_systems(checked);
    services_without_interface(checked);
}

fn component_reference_types(checked: &mut Checked<'_>) {
    for component in get_structs(checked.ast) {
        if !deep_implements(component, "IComponent") {
            continue;
        }
        for field in get_fields(component) {
            for reference in REFERENCE_TYPES {
                if starts(&field.type_name, reference) {
                    checked.add(
                        IssueSeverity::Error,
                        IssueCategory::StradaSpecific,
                        "component-reference-type",
                        field.line,
                        say!("ECS Component '", component.name, "' has reference type field '", field.name, "' (", field.type_name, ")"),
                        Some(say!("ECS components should be unmanaged structs. Use NativeArray or fixed buffers instead.")),
                    );
                }
            }
        }
    }
}

fn systems_without_query(checked: &mut Checked<'_>) {
    let has_query = ["EntityQuery", "CreateQuery", "World.Get"]
        .iter()
        .any(|word| occurrences(checked.content, word) > 0);
    if has_query {
        return;
    }
    for cls in checked.classes {
        if deep_inherits_from(*cls, "SystemBase") || deep_inherits_from(*cls, "JobSystemBase") {
            checked.add(
                IssueSeverity::Info,
                IssueCategory::StradaSpecific,
                "system-no-query",
                cls.line,
                say!("System '", cls.name, "' has no EntityQuery — may not process any entities"),
                Some(say!("Add an EntityQuery to filter and process entities, or convert to a regular service if not ECS-related")),
            );
        }
    }
}

fn modules_with_too_many_systems(checked: &mut Checked<'_>) {
    let systems =
        occurrences(checked.content, "AddSystem") + occurrences(checked.content, "RegisterSystem");
    for cls in checked.classes {
        if (deep_inherits_from(*cls, "ModuleConfig") || ends(&cls.name, "ModuleConfig"))
            && systems > MODULE_SYSTEM_LIMIT
        {
            checked.add(
                IssueSeverity::Warning,
                IssueCategory::StradaSpecific,
                "module-too-many-systems",
                cls.line,
                say!(
                    "Module '",
                    cls.name,
                    format!("' registers {systems} systems (threshold: {MODULE_SYSTEM_LIMIT})")
                ),
                Some(say!(
                    "Split into multiple smaller modules for better separation of concerns"
                )),
            );
        }
    }
}

fn services_without_interface(checked: &mut Checked<'_>) {
    for cls in checked.classes {
        if ends(&cls.name, "Service")
            && !cls.modifiers.iter().any(|m| m == "abstract")
            && cls
                .base_types
                .iter()
                .all(|base| !starts(&strip_angles(base), "I"))
        {
            checked.add(
                IssueSeverity::Info,
                IssueCategory::StradaSpecific,
                "service-no-interface",
                cls.line,
                say!(
                    "Service '",
                    cls.name,
                    "' has no interface — cannot be mocked or substituted in DI"
                ),
                Some(say!(
                    "Create 'I",
                    cls.name,
                    "' interface and register it in the DI container"
                )),
            );
        }
    }
}
