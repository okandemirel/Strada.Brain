//! Reading the build, test and shell tools' output.

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};

use super::categories::{ErrorCategory, category_of};
use crate::re::Pattern;

/// One diagnostic of a build, or one failed test.
pub(super) struct StructuredError {
    pub(super) file: JsString,
    pub(super) line: f64,
    pub(super) code: String,
    pub(super) message: JsString,
    pub(super) category: ErrorCategory,
}

/// What an exposure says about the diagnostics behind it.
pub(super) struct Observation {
    pub(super) file_path: Option<String>,
    pub(super) metadata: Object,
}

/// The groups of each match of `pattern`, cut from the text itself: every match of a `g` pattern,
/// else the first.
fn matches(
    pattern: Pattern,
    content: &JsString,
    global: bool,
) -> Result<Vec<Vec<Option<JsString>>>, JsError> {
    pattern.0.with_borrow_mut(|regex| {
        regex.set_last_index(0);
        let mut found = Vec::new();
        while let Some(m) = regex.engine().try_exec(content.units())? {
            found.push(
                m.captures
                    .iter()
                    .map(|range| {
                        range.map(|(from, to)| {
                            let units = content.units().get(from..to).unwrap_or_default();
                            JsString::from_units(units.to_vec())
                        })
                    })
                    .collect(),
            );
            if !global {
                break;
            }
        }
        Ok(found)
    })
}

fn group(captures: &[Option<JsString>], i: usize) -> JsString {
    captures.get(i).cloned().flatten().unwrap_or_default()
}

pub(super) fn might_contain_errors(tool_name: &str, content: &JsString) -> bool {
    let holds = |needle: &str| content.index_of(&JsString::from(needle), 0).is_some();
    match tool_name {
        "dotnet_build" => holds("### Errors"),
        "dotnet_test" => holds("FAILED"),
        _ => false,
    }
}

/// The formatted lines of the build tool: `path(line,column): CODE — message`.
pub(super) fn build_errors(content: &JsString) -> Result<Vec<StructuredError>, JsError> {
    let line = re!(r"^\s*(.+?)\((\d+),(\d+)\):\s+(\w+)\s+—\s+(.+)$", "gm");
    Ok(matches(line, content, true)?
        .iter()
        .map(|m| {
            let code = group(m, 4).to_string_lossy();
            StructuredError {
                file: group(m, 1),
                line: group(m, 2).to_string_lossy().parse().unwrap_or(f64::NAN),
                category: category_of(&code),
                code,
                message: group(m, 5),
            }
        })
        .collect())
}

/// The failed tests of the test tool.
pub(super) fn test_failures(content: &JsString) -> Result<Vec<StructuredError>, JsError> {
    let line = re!(r"^\s+✗\s+(.+)$", "gm");
    Ok(matches(line, content, true)?
        .iter()
        .map(|m| StructuredError {
            file: JsString::new(),
            line: 0.0,
            code: "TEST_FAIL".to_owned(),
            message: JsString::from_units(sb_js::trim_units(group(m, 1).units()).to_vec()),
            category: ErrorCategory::TestFailure,
        })
        .collect())
}

/// What the first runtime error pattern that matches says.
pub(super) fn runtime_error(content: &JsString) -> Result<Option<JsString>, JsError> {
    let patterns = [
        re!(r"(?:Unhandled\s+)?(?:Exception|Error):\s+(.+)", ""),
        re!(r"FATAL:\s+(.+)", "i"),
        re!(r"panic:\s+(.+)", ""),
    ];
    for pattern in patterns {
        if let Some(m) = matches(pattern, content, false)?.first() {
            let text = group(m, 1);
            let trimmed = sb_js::trim_units(text.units()).to_vec();
            return Ok(Some(JsString::from_units(trimmed)));
        }
    }
    Ok(None)
}

/// `[...new Set(items)]`.
fn unique(items: impl Iterator<Item = JsString>) -> Vec<JsString> {
    let mut out: Vec<JsString> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// The per-error detail travels with the one exposure of a failure.
pub(super) fn observation_context(content: &JsString) -> Result<Option<Observation>, JsError> {
    let errors = build_errors(content)?;
    if errors.is_empty() {
        return Ok(None);
    }
    let files = unique(
        errors
            .iter()
            .map(|e| e.file.clone())
            .filter(|f| !f.is_empty()),
    );
    let codes = unique(errors.iter().map(|e| JsString::from(e.code.as_str())));
    let categories = unique(
        errors
            .iter()
            .map(|e| JsString::from(e.category.learning().as_str())),
    );
    let array =
        |items: &[JsString]| Value::Array(items.iter().cloned().map(Value::String).collect());
    let mut metadata = Object::new();
    metadata.insert("errorCodes", array(&codes));
    metadata.insert("errorCategories", array(&categories));
    metadata.insert("files", array(files.get(..12).unwrap_or(&files)));
    Ok(Some(Observation {
        file_path: files.first().map(JsString::to_string_lossy),
        metadata,
    }))
}
