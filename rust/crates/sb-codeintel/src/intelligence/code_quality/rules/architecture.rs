//! How a file and its interfaces are laid out.

use super::{Checked, say};
use crate::intelligence::code_quality::report::{IssueCategory, IssueSeverity};
use crate::intelligence::csharp_deep_parser::get_interfaces;

const FAT_INTERFACE: usize = 10;

pub(super) fn issues(checked: &mut Checked<'_>) {
    let classes = checked.classes;
    // More than one class in a file, nested ones counted too.
    if classes.len() > 1 {
        let mut names = sb_js::JsString::new();
        for (i, cls) in classes.iter().enumerate() {
            if i > 0 {
                names.push_str(", ");
            }
            names.push(&cls.name);
        }
        checked.add(
            IssueSeverity::Info,
            IssueCategory::Architecture,
            "multiple-classes-per-file",
            1,
            say!(
                format!("File contains {} top-level classes (", classes.len()),
                names,
                ")"
            ),
            Some(say!("Follow C# convention: one type per file")),
        );
    }
    for interface in get_interfaces(checked.ast) {
        let count = interface.members.len();
        if count > FAT_INTERFACE {
            checked.add(
                IssueSeverity::Info,
                IssueCategory::Architecture,
                "fat-interface",
                interface.line,
                say!(
                    "Interface '",
                    interface.name,
                    format!("' has {count} members — consider splitting")
                ),
                Some(say!(
                    "Apply Interface Segregation Principle: split into smaller, focused interfaces"
                )),
            );
        }
    }
}
