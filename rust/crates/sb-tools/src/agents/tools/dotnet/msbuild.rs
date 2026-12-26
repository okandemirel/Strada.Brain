//! MSBuild's console lines: `path(line,col): error|warning CODE: message`.

use sb_js::JsError;
use sb_js::number::parse_int;

use crate::agents::tools::shell_guard::{fixed, group, lossy, units};

#[derive(Clone, Debug, PartialEq)]
pub struct BuildError {
    pub file: String,
    pub line: f64,
    pub column: f64,
    pub code: String,
    pub message: String,
    /// `error` or `warning`.
    pub severity: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildOutput {
    pub errors: Vec<BuildError>,
    pub warnings: Vec<BuildError>,
}

fixed!(
    BUILD_LINE,
    r"^(.+?)\((\d+),(\d+)\):\s+(error|warning)\s+(\w+):\s+(.+)$",
    "gm"
);

/// # Errors
/// The matcher's own limits.
pub fn parse_build_output(output: &str) -> Result<BuildOutput, JsError> {
    let text = units(output);
    let mut parsed = BuildOutput::default();
    for found in sb_js::jsre::match_all(&text, &BUILD_LINE)? {
        let part = |i| lossy(&group(&found, &text, i).unwrap_or_default());
        let entry = BuildError {
            file: part(1),
            line: parse_int(&part(2), 10),
            column: parse_int(&part(3), 10),
            code: part(5),
            message: part(6),
            severity: part(4),
        };
        if entry.severity == "error" {
            parsed.errors.push(entry);
        } else {
            parsed.warnings.push(entry);
        }
    }
    Ok(parsed)
}
