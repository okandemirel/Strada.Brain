//! What a test run proved.

use sb_js::number::number_to_string;

use super::trx::TestSummary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Passed,
    Failed,
    NotMeasured,
}

impl Verdict {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Verdict::Passed => "PASSED",
            Verdict::Failed => "FAILED",
            Verdict::NotMeasured => "NOT MEASURED",
        }
    }
}

/// PASSED needs a clean exit and readable reports in which tests ran and none failed. A
/// non-zero exit, a timeout, or a recorded failure is FAILED. Everything else is NOT
/// MEASURED: `dotnet test` exits 0 for a filter that matches nothing and for a solution with
/// no test project.
pub(crate) fn judge_test_run(
    exit_code: i32,
    timed_out: bool,
    summary: &TestSummary,
    reports: usize,
    unreadable: u32,
) -> (Verdict, Option<String>) {
    if timed_out || exit_code != 0 {
        if summary.failed > 0.0 {
            return (Verdict::Failed, None);
        }
        let reason = if timed_out {
            "dotnet test was stopped at its time limit before it recorded a failed test — see the output below.".to_owned()
        } else {
            format!(
                "dotnet test exited with code {exit_code} and recorded no failed test — see the output below."
            )
        };
        return (Verdict::Failed, Some(reason));
    }
    if summary.failed > 0.0 {
        return (Verdict::Failed, None);
    }
    let not_measured = |reason: String| (Verdict::NotMeasured, Some(reason));
    if unreadable > 0 {
        return not_measured(format!(
            "{unreadable} test report(s) could not be read, so this run's outcome is unknown."
        ));
    }
    if reports == 0 {
        return not_measured("No test ran: dotnet test wrote no test report (no test project was found, or no test host started).".to_owned());
    }
    if summary.passed == 0.0 {
        return not_measured(if summary.skipped > 0.0 {
            format!(
                "No test ran: all {} were skipped.",
                number_to_string(summary.skipped)
            )
        } else {
            "No test ran: 0 tests were executed (a filter that matched nothing, or no test was discovered).".to_owned()
        });
    }
    (Verdict::Passed, None)
}
