//! The rules, run in the order the original runs them.

mod architecture;
mod size;
mod strada;
mod style;

pub(super) use sb_js::js_concat as text;
use sb_js::{JsError, JsString};

use super::report::{IssueCategory, IssueSeverity, QualityIssue};
use crate::intelligence::csharp_deep_parser::{CSharpAst, ClassDecl};

/// The file the rules read, and what they found.
pub(super) struct Checked<'a> {
    pub(super) ast: &'a CSharpAst,
    /// `getClasses(ast)`.
    pub(super) classes: &'a [&'a ClassDecl],
    pub(super) content: &'a [u16],
    /// `content.split("\n")`.
    pub(super) lines: &'a [&'a [u16]],
    pub(super) file_path: &'a str,
    pub(super) issues: Vec<QualityIssue>,
}

impl Checked<'_> {
    pub(super) fn add(
        &mut self,
        severity: IssueSeverity,
        category: IssueCategory,
        rule: &'static str,
        line: usize,
        message: JsString,
        suggestion: Option<JsString>,
    ) {
        self.issues.push(QualityIssue {
            severity,
            category,
            rule,
            message,
            file_path: self.file_path.to_owned(),
            line,
            suggestion,
        });
    }
}

macro_rules! say {
    ($($part:expr),+ $(,)?) => {
        $crate::intelligence::code_quality::rules::text(&[$(&sb_js::JsString::from($part.clone())),+])
    };
}
pub(super) use say;

pub(super) fn run(checked: &mut Checked<'_>) -> Result<(), JsError> {
    size::god_classes(checked);
    size::long_methods(checked);
    size::too_many_parameters(checked);
    size::deep_inheritance(checked);
    style::empty_catch_blocks(checked)?;
    style::magic_numbers(checked)?;
    style::naming_conventions(checked);
    strada::anti_patterns(checked);
    architecture::issues(checked);
    Ok(())
}
