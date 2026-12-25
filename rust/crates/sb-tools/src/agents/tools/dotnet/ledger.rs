//! Builds that failed: per workspace, those not since followed by a clean build of the same
//! target and configuration.
//!
//! A failed compile leaves bin/ holding the last build that succeeded, and
//! `dotnet test --no-build` runs that DLL.

use std::cell::RefCell;
use std::future::ready;

use sb_js::{JsError, JsString, path};

use crate::agents::tools::fsx;
use crate::agents::tools::js::{cwd, join, join_with};
use crate::agents::tools::shell_guard::{exec, fixed, group, test, units};

type Failures = Vec<(JsString, JsString)>;

thread_local! {
    static FAILED_BUILDS: RefCell<Vec<(String, Failures)>> = const { RefCell::new(Vec::new()) };
}

const MAX_TRACKED_WORKSPACES: usize = 256;

/// Forgets every failed build of this thread, as a fresh process would.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_failed_builds() {
    FAILED_BUILDS.with_borrow_mut(Vec::clear);
}

// An MSBuild error line: compile (CS1002), analyzer (xUnit1001), restore (NU1101), MSBuild
// (MSB3027), or one with no code. A `dotnet test` whose tests failed prints none.
fixed!(
    MSBUILD_ERROR_LINE,
    r"^.*?:\s+error\s+(?:[A-Za-z]+\d+)?:.*$",
    "m"
);

pub(crate) fn has_error_line(output: &str) -> Result<bool, JsError> {
    test(&MSBUILD_ERROR_LINE, &units(output))
}

/// The real path, so a lexical and a resolved spelling of one root agree.
pub(crate) async fn workspace_key(project_path: String) -> String {
    ready(fsx::real_path(&project_path))
        .await
        .unwrap_or_else(|_| path::resolve(&[&project_path], cwd))
}

#[derive(Clone, Debug)]
pub(crate) struct BuildTarget {
    pub full_path: Option<JsString>,
    pub label: JsString,
}

pub(crate) struct Built<'a> {
    pub exit_code: i32,
    pub timed_out: bool,
    pub output: &'a str,
}

pub(crate) fn record_build(
    workspace: &str,
    by: &str,
    target: &BuildTarget,
    config: &JsString,
    result: &Built<'_>,
    failed: bool,
) -> Result<(), JsError> {
    let key = join(&[
        &target.full_path.clone().unwrap_or_default(),
        &JsString::from("\0"),
        config,
    ]);
    if !failed {
        FAILED_BUILDS.with_borrow_mut(|builds| {
            if let Some(at) = builds.iter().position(|(held, _)| held == workspace)
                && let Some((_, failures)) = builds.get_mut(at)
            {
                failures.retain(|(held, _)| *held != key);
                if failures.is_empty() {
                    builds.remove(at);
                }
            }
        });
        return Ok(());
    }
    FAILED_BUILDS.with_borrow_mut(|builds| {
        if !builds.iter().any(|(held, _)| held == workspace) {
            builds.push((workspace.to_owned(), Vec::new()));
            if builds.len() > MAX_TRACKED_WORKSPACES {
                builds.remove(0);
            }
        }
    });
    let output = units(result.output);
    let first_error = match exec(&MSBUILD_ERROR_LINE, &output)? {
        Some(found) => {
            let line = group(&found, &output, 0).unwrap_or_default();
            JsString::from_units(sb_js::trim_units(&line).to_vec()).slice(0, Some(300))
        }
        None => JsString::default(),
    };
    let outcome = if result.timed_out {
        "timed out".to_owned()
    } else if result.exit_code != 0 {
        format!("exit code {}", result.exit_code)
    } else {
        "failed".to_owned()
    };
    let mut line = join(&[
        &JsString::from(format!("{by} of ").as_str()),
        &target.label,
        &JsString::from(" ("),
        config,
        &JsString::from(format!("): {outcome}").as_str()),
    ]);
    if !first_error.is_empty() {
        line.push_str(" — ");
        line.push(&first_error);
    }
    FAILED_BUILDS.with_borrow_mut(|builds| {
        if let Some((_, failures)) = builds.iter_mut().find(|(held, _)| held == workspace) {
            match failures.iter_mut().find(|(held, _)| *held == key) {
                Some((_, held)) => *held = line,
                None => failures.push((key, line)),
            }
        }
    });
    Ok(())
}

pub(crate) fn outstanding_failures(workspace: &str) -> Vec<JsString> {
    FAILED_BUILDS.with_borrow(|builds| {
        builds
            .iter()
            .find(|(held, _)| held == workspace)
            .map(|(_, failures)| failures.iter().map(|(_, line)| line.clone()).collect())
            .unwrap_or_default()
    })
}

/// The lines that list failures, indented.
pub(crate) fn listed(failures: &[JsString]) -> Vec<JsString> {
    failures
        .iter()
        .map(|failure| join(&[&JsString::from("  "), failure]))
        .collect()
}

pub(crate) fn stale_bin_notice(head: &str, failures: &[JsString]) -> JsString {
    let mut lines = vec![
        JsString::from("Result: NOT MEASURED"),
        JsString::from(
            format!("{head} the DLLs the last successful build left in bin/, and a build that failed after it means they are not the code on disk:")
                .as_str(),
        ),
    ];
    lines.extend(listed(failures));
    lines.push(JsString::from(
        "Fix the build and build again, or run dotnet test without --no-build so it compiles what it tests.",
    ));
    join_with(&lines, "\n")
}
