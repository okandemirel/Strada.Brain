//! `tests/integration/nunit-results.ts`: the counts of the top-level `<test-run>` element.

use sb_js::number::parse_int;
use sb_js::{JsError, Regex};

#[derive(Clone, Debug, PartialEq)]
pub struct TestRunOutcome {
    pub result: String,
    pub total: f64,
    pub passed: f64,
    pub failed: f64,
}

/// `None` where there is no `<test-run>` element: a run that wrote no results did not pass.
pub fn parse_test_run(xml: &str) -> Result<Option<TestRunOutcome>, JsError> {
    let Some(element) = Regex::new("<test-run\\b[^>]*>", "")?
        .exec(xml)?
        .and_then(|found| found.groups.into_iter().next().flatten())
    else {
        return Ok(None);
    };
    let attr = |name: &str| -> Result<Option<String>, JsError> {
        Ok(Regex::new(&format!("\\b{name}=\"([^\"]*)\""), "")?
            .exec(&element)?
            .and_then(|found| found.groups.into_iter().nth(1).flatten()))
    };
    // `parseInt(…, 10) || 0`: NaN and -0 read 0.
    let count = |name: &str| -> Result<f64, JsError> {
        let parsed = parse_int(&attr(name)?.unwrap_or_default(), 10);
        Ok(if parsed.is_nan() || parsed == 0.0 {
            0.0
        } else {
            parsed
        })
    };
    Ok(Some(TestRunOutcome {
        result: attr("result")?.unwrap_or_default(),
        total: count("total")?,
        passed: count("passed")?,
        failed: count("failed")?,
    }))
}
