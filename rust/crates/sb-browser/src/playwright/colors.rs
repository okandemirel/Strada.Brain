//! Whether the client colours its call log: `supports-colors` of the `colors` package, asked
//! without a stream (so no terminal is looked at).

use std::ffi::OsString;

#[cfg(test)]
#[path = "colors_test.rs"]
mod test;

/// `colors.enabled`. The package also reads `--color` and `--no-color` from the arguments of the
/// process, which the program does not take.
pub(super) fn enabled(var: impl Fn(&str) -> Option<OsString>, windows: bool) -> bool {
    let text = |name| var(name).map(|value| value.to_string_lossy().into_owned());
    let has = |name| var(name).is_some();
    // `forceColor`: any value but one `parseInt` reads as zero, the empty one too.
    let force = text("FORCE_COLOR").map(|value| !reads_as_zero(&value));
    if force == Some(false) {
        return false;
    }
    let min = force == Some(true);
    if windows {
        return true;
    }
    if has("CI") {
        let known = ["TRAVIS", "CIRCLECI", "APPVEYOR", "GITLAB_CI"];
        return known.into_iter().any(has) || text("CI_NAME").as_deref() == Some("codeship") || min;
    }
    if let Some(version) = text("TEAMCITY_VERSION") {
        return teamcity(&version);
    }
    let program = text("TERM_PROGRAM");
    if matches!(
        program.as_deref(),
        Some("iTerm.app" | "Hyper" | "Apple_Terminal")
    ) {
        return true;
    }
    let term = sb_js::to_lower_case(&text("TERM").unwrap_or_default());
    term.ends_with("-256")
        || term.ends_with("-256color")
        || ["screen", "xterm", "vt100", "rxvt"]
            .iter()
            .any(|start| term.starts_with(start))
        || ["color", "ansi", "cygwin", "linux"]
            .iter()
            .any(|part| term.contains(part))
        || has("COLORTERM")
        || min
}

/// `parseInt(value, 10) === 0`: leading blanks and a sign, then digits that are all zero.
fn reads_as_zero(value: &str) -> bool {
    let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let value = value.strip_prefix(['+', '-']).unwrap_or(value);
    let digits: Vec<char> = value.chars().take_while(char::is_ascii_digit).collect();
    !digits.is_empty() && digits.iter().all(|&digit| digit == '0')
}

/// `/^(9\.(0*[1-9]\d*)\.|\d{2,}\.)/`.
fn teamcity(version: &str) -> bool {
    let number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let mut parts = version.split('.');
    let (major, minor, last) = (parts.next(), parts.next(), parts.next());
    match (major, minor) {
        (Some("9"), Some(minor)) if last.is_some() && number(minor) => {
            minor.bytes().any(|digit| digit != b'0')
        }
        (Some(major), Some(_)) => major.chars().nth(1).is_some() && number(major),
        _ => false,
    }
}
