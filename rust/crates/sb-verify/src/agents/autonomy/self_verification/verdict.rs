//! What a verifier's own output says.

use sb_js::JsError;
use sb_js::json::{Object, Value};

use super::shell_classifier::infrastructure_failure;
use crate::re::Pattern;

/// The `opts` of [`verification_is_conclusive`].
#[derive(Clone, Copy, Debug, Default)]
pub struct ConclusiveOptions {
    pub shell: bool,
    pub needs_verdict: bool,
}

fn any(patterns: &[Pattern], text: &str) -> Result<bool, JsError> {
    for pattern in patterns {
        if pattern.test(text)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Does this verifier's own output settle anything? A body that is empty, still in progress, or
/// a usage dump is not a verdict.
pub fn verification_is_conclusive(body: &str, opts: ConclusiveOptions) -> Result<bool, JsError> {
    let text = sb_js::trim(body);
    // A silent shell verifier is a pass; an MCP tool that answers `{}` has told nothing.
    if text.is_empty() || text == "{}" || text == "[]" {
        return Ok(opts.shell && !opts.needs_verdict);
    }
    if re!(
        r#""?status"?\s*[:=]\s*"?(?:unavailable|unknown|pending|queued|running|error|idle|noop)"?"#,
        "i"
    )
    .test(text)?
    {
        return Ok(false);
    }
    if !opts.shell
        && re!(
            r#""verified"\s*:\s*false|"source"\s*:\s*"unavailable""#,
            "i"
        )
        .test(text)?
        && !re!(r#""?compileIssueCount"?\s*[:=]\s*[1-9]"#, "i").test(text)?
    {
        return Ok(false);
    }
    // A verifier behind `||` must show its own verdict before it is believed.
    if opts.needs_verdict
        && !re!(
            r"\b(?:succeeded|success|passed|0 errors?|no errors?|build succeeded|compil\w+ succeeded)\b",
            "i"
        )
        .test(text)?
    {
        return Ok(false);
    }
    if re!(
        r#""?is(?:Compiling|Reloading)"?\s*[:=]\s*true|\bcompilation in progress\b|\bcompiling\b\s*\.{3}"#,
        "i"
    )
    .test(text)?
    {
        return Ok(false);
    }
    // A help screen is the tool explaining itself, not a build.
    if re!(r"^\s*(?:usage|description):", "im").test(text)?
        && !re!(r"\berror\b|\bpassed\b|\bsucceeded\b", "i").test(text)?
    {
        return Ok(false);
    }
    Ok(!re!(r"^Result: NOT MEASURED\b", "m").test(text)?)
}

/// Tools that run tests, as opposed to compiling the assemblies that hold them.
const TEST_RUNNING_TOOLS: &[&str] = &[
    "unity_playmode_verify",
    "unity_playthrough",
    "unity_test_run",
    "unity_playmode_test",
    "unity_editmode_test",
    "dotnet_test",
];

/// Tools that answer with the Unity Test Framework record as it is.
pub(super) const UNITY_TEST_RECORD_TOOLS: &[&str] = &[
    "unity_test_run",
    "unity_test_results",
    "unity_test_rerun_failed",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TestRecord {
    Failed,
    Passed,
    Unmeasured,
}

/// What a finished Unity test record says; `None` when it is not one.
pub(super) fn unity_test_record_verdict(text: &str) -> Result<Option<TestRecord>, JsError> {
    let result = re!(r#""result"\s*:\s*"([A-Za-z]+)""#, "u")
        .group(text)?
        .map(|r| sb_js::to_lower_case(&r));
    let counted = |found: Option<String>| found.map_or(0.0, |n| sb_js::number::to_number(&n));
    let failed = counted(re!(r#""failed"\s*:\s*(\d+)"#, "u").group(text)?);
    if result.as_deref() == Some("failed") || failed > 0.0 {
        return Ok(Some(TestRecord::Failed));
    }
    let Some(result) = result else {
        return Ok(None);
    };
    let passed = counted(re!(r#""passed"\s*:\s*(\d+)"#, "u").group(text)?);
    Ok(Some(if result == "passed" && passed > 0.0 {
        TestRecord::Passed
    } else {
        TestRecord::Unmeasured
    }))
}

/// Whether a call that never reached its check says so instead of a verdict.
pub(super) fn verifier_never_ran(body: &str, metadata: Option<&Object>) -> Result<bool, JsError> {
    if infrastructure_failure(body, metadata)? {
        return Ok(true);
    }
    any(
        &[
            re!(r"^Unity bridge unavailable\b", "u"),
            re!(
                r"^The previous '[^']+' call \(started [^)]*\) has not returned yet\b",
                "u"
            ),
            re!(
                r"^Error in [\w.-]+ \(elapsed=\d+ms\): StradaMCP tool '[^']+' timed out after \d+ms\b",
                "u"
            ),
            re!(
                r"^Invalid argument for '[^']+': input did not match expected schema\b",
                "u"
            ),
            re!(r"^projectPath .+ is outside this run's project\b", "u"),
            re!(r#"^\{\s*"status"\s*:\s*"timeout""#, "u"),
            re!(
                r"^PlayMode tests never ran\b[^\n]*\n?[^\n]*\bthis is not (?:a test problem|evidence about the tests)\b",
                "iu"
            ),
        ],
        sb_js::trim_start(body),
    )
}

/// A test runner's own summary saying tests failed.
fn reports_test_failure(text: &str) -> Result<bool, JsError> {
    any(
        &[
            re!(
                r"\b\d+ of \d+ tests? failed|PlayMode verification FAILED",
                "i"
            ),
            re!(r"\bFailed!\s+-\s+Failed:\s*[1-9]", ""),
            re!(r"^\s*Test Run Failed\.", "m"),
            re!(r"^\s*(?:Test Files|Tests)\s+[1-9]\d* failed\b", "m"),
            re!(r"^\s*(?:Test Suites|Tests):\s+[1-9]\d* failed\b", "m"),
            re!(
                r"^[=\s]*(?:\d+ \w+, )*[1-9]\d* (?:failed|errors?)\b[^\n]*\bin [\d.]+s\b",
                "m"
            ),
        ],
        text,
    )
}

/// A verifier's own output saying it failed, whatever its error flag says.
pub(super) fn output_reports_failure(
    tool_name: &str,
    text: &str,
    test_run: bool,
) -> Result<bool, JsError> {
    if (test_run && reports_test_failure(text)?)
        || any(
            &[
                re!(r#""?success"?\s*[:=]\s*false"#, "i"),
                re!(r#""?compileIssueCount"?\s*[:=]\s*[1-9]"#, "i"),
                re!(
                    r"\bbuild failed\b|\bcompilation failed\b|\b[1-9]\d* Error\(s\)",
                    "i"
                ),
            ],
            text,
        )?
    {
        return Ok(true);
    }
    // A Unity run that died is not a run that passed, and only a Unity tool's summary says so.
    if !tool_name.starts_with("unity_") {
        return Ok(false);
    }
    Ok(re!(r"\bunityExit=(-?\d+)\b", "")
        .group(text)?
        .is_some_and(|code| code != "0"))
}

/// The runner's line saying no test ran, or `None` when none says so or some test passed.
pub(super) fn no_test_ran_line(text: &str) -> Result<Option<String>, JsError> {
    let passed = [
        re!(r"\bPassed!\s+-\s+Failed:\s*\d+,\s*Passed:\s*[1-9]", ""),
        re!(r"^\s*Passed:\s*[1-9]\d*\s*$", "m"),
        re!(r"^\s*Tests\s+(?:\d+ \w+ \| )*[1-9]\d* passed\b", "m"),
    ];
    if any(&passed, text)? {
        return Ok(None);
    }
    for pattern in [
        re!(r"^No test matches the given testcase filter\b", "m"),
        re!(r"^No test is available in\b", "m"),
        re!(r"^No test files found, exiting with code 0\b", "m"),
        re!(
            r"^\s*Tests\s+\d+ (?:skipped|todo)(?: \| \d+ (?:skipped|todo))* \(\d+\)\s*$",
            "m"
        ),
    ] {
        if let Some(line) = pattern.exec(text)?.and_then(|m| crate::re::group(&m, 0)) {
            return Ok(Some(sb_js::trim(&line).to_owned()));
        }
    }
    Ok(None)
}

/// `"passed" | "failed" | "unmeasured"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputVerdict {
    Passed,
    Failed,
    Unmeasured,
}

impl OutputVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            OutputVerdict::Passed => "passed",
            OutputVerdict::Failed => "failed",
            OutputVerdict::Unmeasured => "unmeasured",
        }
    }
}

/// What one verifier call answered, read from what a step list keeps of it.
pub fn verifier_output_verdict(
    tool_name: &str,
    is_error: bool,
    output: &str,
) -> Result<OutputVerdict, JsError> {
    let shell = tool_name == "shell_exec";
    let command = if shell {
        re!(r"^\$ ([^\n]*)", "u").group(output)?.unwrap_or_default()
    } else {
        String::new()
    };
    let test_run = runs_tests(tool_name, Some(&command))?;
    let record = if UNITY_TEST_RECORD_TOOLS.contains(&tool_name) {
        unity_test_record_verdict(output)?
    } else {
        None
    };
    if record == Some(TestRecord::Failed) || output_reports_failure(tool_name, output, test_run)? {
        return Ok(OutputVerdict::Failed);
    }
    if is_error {
        // A step keeps no metadata; the shell's footer says how it ended.
        let footer = if shell {
            re!(
                r"^\$ [^\n]*\nExit code: (\d+)[^\n]*(\n⚠ Command timed out)?",
                "u"
            )
            .exec(output)?
        } else {
            None
        };
        let metadata = footer.map(|m| {
            let code = crate::re::group(&m, 1).unwrap_or_default();
            let mut metadata = Object::new();
            metadata.insert("exitCode", Value::from(sb_js::number::to_number(&code)));
            metadata.insert("timedOut", Value::from(crate::re::group(&m, 2).is_some()));
            metadata
        });
        return Ok(if verifier_never_ran(output, metadata.as_ref())? {
            OutputVerdict::Unmeasured
        } else {
            OutputVerdict::Failed
        });
    }
    let counts_cut_off = re!(r#""result"\s*:\s*"Passed""#, "u").test(output)?
        && !re!(r#""passed"\s*:"#, "u").test(output)?;
    if (record == Some(TestRecord::Unmeasured) && !counts_cut_off)
        || (test_run && no_test_ran_line(output)?.is_some())
    {
        return Ok(OutputVerdict::Unmeasured);
    }
    let opts = ConclusiveOptions {
        shell,
        needs_verdict: false,
    };
    Ok(if verification_is_conclusive(output, opts)? {
        OutputVerdict::Passed
    } else {
        OutputVerdict::Unmeasured
    })
}

/// Whether the call runs tests. `command` is the shell call's.
pub(super) fn runs_tests(tool_name: &str, command: Option<&str>) -> Result<bool, JsError> {
    if TEST_RUNNING_TOOLS.contains(&tool_name) {
        return Ok(true);
    }
    if tool_name != "shell_exec" {
        return Ok(false);
    }
    re!(
        r"\b(?:vitest|jest|pytest|dotnet\s+test|npm\s+(?:run\s+)?test|yarn\s+test)\b",
        "iu"
    )
    .test(command.unwrap_or(""))
}
