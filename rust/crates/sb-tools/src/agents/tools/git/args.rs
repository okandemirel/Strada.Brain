//! What a git tool makes of an input member before git sees it.

use sb_js::JsString;

use super::super::js;

/// A ref, branch name, remote or path: nothing that starts with `-` and no shell
/// metacharacters.
pub(super) fn sanitize_git_arg(
    value: &JsString,
    label: &str,
    is_path: bool,
) -> Result<JsString, String> {
    let trimmed = js::trimmed(value);
    let units = trimmed.units();
    if units.is_empty() {
        return Err(format!("{label} is required"));
    }
    if units.first() == Some(&u16::from(b'-')) {
        return Err(format!("{label} must not start with '-'"));
    }
    // A path may hold `\`: the Windows separator, and git runs without a shell.
    let refused = |unit: u16| {
        unit <= 0x1f
            || unit == 0x7f
            || u8::try_from(unit).is_ok_and(|byte| {
                matches!(byte, b';' | b'|' | b'&' | b'$' | b'`' | b'!')
                    || (!is_path && byte == b'\\')
            })
    };
    if units.iter().any(|unit| refused(*unit)) {
        return Err(format!("{label} contains invalid characters"));
    }
    Ok(trimmed)
}
