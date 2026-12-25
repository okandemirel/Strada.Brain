//! Empty catch blocks, magic numbers and names.

use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString, trim_units};

use super::{Checked, say};
use crate::intelligence::code_quality::report::{IssueCategory, IssueSeverity};
use crate::intelligence::csharp_deep_parser::get_fields;
use crate::intelligence::text::is_own_upper;

pub(super) fn empty_catch_blocks(checked: &mut Checked<'_>) -> Result<(), JsError> {
    let mut empty = RegExp::from_str(r"catch\s*(\([^)]*\))?\s*\{\s*\}", "")?;
    for (i, line) in checked.lines.iter().enumerate() {
        if empty.try_test(trim_units(line))? {
            checked.add(
                IssueSeverity::Warning,
                IssueCategory::AntiPattern,
                "empty-catch",
                i + 1,
                say!("Empty catch block swallows exceptions silently"),
                Some(say!(
                    "At minimum, log the exception. Swallowing exceptions hides bugs."
                )),
            );
        }
    }
    Ok(())
}

const ALLOWED_NUMBERS: [&str; 9] = ["0", "1", "2", "-1", "0f", "1f", "0.0f", "1.0f", "100"];

fn starts(line: &[u16], with: &str) -> bool {
    line.starts_with(&with.encode_utf16().collect::<Vec<_>>())
}

fn contains(line: &[u16], word: &str) -> bool {
    let word: Vec<u16> = word.encode_utf16().collect();
    line.windows(word.len()).any(|w| w == word)
}

/// Only the first three are reported.
pub(super) fn magic_numbers(checked: &mut Checked<'_>) -> Result<(), JsError> {
    let mut magic = RegExp::from_str(
        r"(?<![=<>!])(?<!\w)\b(\d+(?:\.\d+)?f?)\b(?![;,}\]])(?!.*(?:const|enum))",
        "",
    )?;
    let mut count = 0;
    for (i, line) in checked.lines.iter().enumerate() {
        let line = trim_units(line);
        if starts(line, "//") || starts(line, "/*") || starts(line, "*") {
            continue;
        }
        if contains(line, "const ") || contains(line, "enum ") {
            continue;
        }
        let Some(found) = magic.try_exec(line)? else {
            continue;
        };
        let number = JsString::from_units(found.group(line, 1).unwrap_or_default().to_vec());
        if !ALLOWED_NUMBERS.iter().any(|n| number == *n) {
            count += 1;
            if count <= 3 {
                checked.add(
                    IssueSeverity::Info,
                    IssueCategory::AntiPattern,
                    "magic-number",
                    i + 1,
                    say!("Magic number '", number, "' found"),
                    Some(say!("Extract into a named constant for readability")),
                );
            }
        }
    }
    Ok(())
}

pub(super) fn naming_conventions(checked: &mut Checked<'_>) {
    for cls in checked.classes {
        // Classes are PascalCase.
        if !cls.name.units().first().is_none_or(|&u| is_own_upper(u)) {
            checked.add(
                IssueSeverity::Warning,
                IssueCategory::Naming,
                "class-naming",
                cls.line,
                say!("Class '", cls.name, "' should use PascalCase"),
                None,
            );
        }
        // Private fields start with `_`.
        for field in get_fields(*cls) {
            let has = |word: &str| field.modifiers.iter().any(|m| m == word);
            if has("private")
                && !has("const")
                && !has("static")
                && field.name.units().first() != Some(&u16::from(b'_'))
            {
                checked.add(
                    IssueSeverity::Info,
                    IssueCategory::Naming,
                    "private-field-prefix",
                    field.line,
                    say!(
                        "Private field '",
                        field.name,
                        "' in '",
                        cls.name,
                        "' should start with '_'"
                    ),
                    None,
                );
            }
        }
    }
}
