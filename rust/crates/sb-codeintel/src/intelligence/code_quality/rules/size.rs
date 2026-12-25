//! Classes, methods and parameter lists that are too large.

use super::{Checked, say};
use crate::intelligence::code_quality::report::{IssueCategory, IssueSeverity};
use crate::intelligence::csharp_deep_parser::{
    get_constructors, get_fields, get_methods, get_properties,
};

const GOD_CLASS_METHODS: usize = 20;
const GOD_CLASS_FIELDS: usize = 15;
const LONG_METHOD_LINES: usize = 50;
const TOO_MANY_PARAMS: usize = 5;
const TOO_MANY_DEPENDENCIES: usize = 6;
const DEEP_INHERITANCE: usize = 3;

pub(super) fn god_classes(checked: &mut Checked<'_>) {
    for cls in checked.classes {
        let methods = get_methods(*cls).len();
        let fields = get_fields(*cls).len() + get_properties(*cls).len();
        if methods > GOD_CLASS_METHODS {
            checked.add(
                IssueSeverity::Warning,
                IssueCategory::AntiPattern,
                "god-class-methods",
                cls.line,
                say!(
                    "Class '",
                    cls.name,
                    format!("' has {methods} methods (threshold: {GOD_CLASS_METHODS})")
                ),
                Some(say!(
                    "Split '",
                    cls.name,
                    "' into smaller, focused classes using the Single Responsibility Principle"
                )),
            );
        }
        if fields > GOD_CLASS_FIELDS {
            checked.add(
                IssueSeverity::Warning,
                IssueCategory::AntiPattern,
                "god-class-fields",
                cls.line,
                say!(
                    "Class '",
                    cls.name,
                    format!("' has {fields} fields/properties (threshold: {GOD_CLASS_FIELDS})")
                ),
                Some(say!(
                    "Extract related fields into separate data classes or components"
                )),
            );
        }
    }
}

pub(super) fn long_methods(checked: &mut Checked<'_>) {
    for cls in checked.classes {
        for method in get_methods(*cls) {
            let lines = method.body_line_count;
            if lines > LONG_METHOD_LINES {
                checked.add(
                    IssueSeverity::Warning,
                    IssueCategory::Complexity,
                    "long-method",
                    method.line,
                    say!(
                        "Method '",
                        cls.name,
                        ".",
                        method.name,
                        format!("' has {lines} lines (threshold: {LONG_METHOD_LINES})")
                    ),
                    Some(say!("Extract logic into smaller helper methods")),
                );
            }
        }
    }
}

pub(super) fn too_many_parameters(checked: &mut Checked<'_>) {
    for cls in checked.classes {
        for method in get_methods(*cls) {
            let count = method.parameters.len();
            if count > TOO_MANY_PARAMS {
                checked.add(
                    IssueSeverity::Info,
                    IssueCategory::Complexity,
                    "too-many-params",
                    method.line,
                    say!(
                        "Method '",
                        cls.name,
                        ".",
                        method.name,
                        format!("' has {count} parameters (threshold: {TOO_MANY_PARAMS})")
                    ),
                    Some(say!(
                        "Group related parameters into a parameter object or use a builder pattern"
                    )),
                );
            }
        }
        for ctor in get_constructors(*cls) {
            let count = ctor.parameters.len();
            if count > TOO_MANY_DEPENDENCIES {
                checked.add(
                    IssueSeverity::Warning,
                    IssueCategory::AntiPattern,
                    "too-many-dependencies",
                    ctor.line,
                    say!("Constructor '", cls.name, format!("' has {count} dependencies (threshold: {TOO_MANY_DEPENDENCIES})")),
                    Some(say!("Class may have too many responsibilities. Consider splitting or using a facade service.")),
                );
            }
        }
    }
}

/// Only direct base types are seen without the other files.
pub(super) fn deep_inheritance(checked: &mut Checked<'_>) {
    for cls in checked.classes {
        let count = cls.base_types.len();
        if count > DEEP_INHERITANCE {
            checked.add(
                IssueSeverity::Info,
                IssueCategory::Complexity,
                "many-base-types",
                cls.line,
                say!(
                    "Class '",
                    cls.name,
                    format!("' implements {count} base types")
                ),
                Some(say!(
                    "Consider using composition over inheritance or splitting interfaces"
                )),
            );
        }
    }
}
