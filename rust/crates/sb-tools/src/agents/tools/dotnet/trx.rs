//! TRX reports (`--logger trx`), the test platform's own record of a run.

use std::future::ready;

use sb_js::jsre::{Match, RegExp};
use sb_js::number::{parse_int, to_number};
use sb_js::{JsError, JsString, path};

use crate::agents::tools::fsx;
use crate::agents::tools::shell_guard::{exec, fixed, fixed_re, group, lossy, units};

#[derive(Clone, Debug, PartialEq)]
pub struct FailedTest {
    pub name: JsString,
    pub error_message: Option<JsString>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TestSummary {
    pub total: f64,
    pub passed: f64,
    pub failed: f64,
    pub skipped: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrxReport {
    pub summary: TestSummary,
    pub failures: Vec<FailedTest>,
}

/// TRX outcomes that are a failure; the rest passed or did not run.
const FAILED_OUTCOMES: [&str; 4] = ["Failed", "Error", "Timeout", "Aborted"];

fixed!(
    ENTITY,
    r"&(?:(lt|gt|quot|apos|amp)|#x([0-9a-f]+)|#(\d+));",
    "gi"
);

/// One pass, so "&amp;lt;" decodes to "&lt;" and not on to "<".
fn xml_text(value: &[u16]) -> Result<Vec<u16>, JsError> {
    let mut out = Vec::new();
    let mut end = 0;
    for found in sb_js::jsre::match_all(value, &ENTITY)? {
        let whole = group(&found, value, 0).unwrap_or_default();
        out.extend_from_slice(value.get(end..found.index).unwrap_or_default());
        end = found.index + whole.len();
        if let Some(name) = group(&found, value, 1) {
            // Under `i` a name in another case is in no table, and stays as written.
            match lossy(&name).as_str() {
                "lt" => out.push(u16::from(b'<')),
                "gt" => out.push(u16::from(b'>')),
                "quot" => out.push(u16::from(b'"')),
                "apos" => out.push(u16::from(b'\'')),
                "amp" => out.push(u16::from(b'&')),
                _ => out.extend(whole),
            }
            continue;
        }
        let code = match group(&found, value, 2) {
            Some(hex) => parse_int(&lossy(&hex), 16),
            None => parse_int(&lossy(&group(&found, value, 3).unwrap_or_default()), 10),
        };
        if code <= f64::from(0x10_ffff_u32) {
            push_code_point(&mut out, code as u32);
        } else {
            out.extend(whole);
        }
    }
    out.extend_from_slice(value.get(end..).unwrap_or_default());
    Ok(out)
}

/// `String.fromCodePoint`, surrogates included.
fn push_code_point(out: &mut Vec<u16>, code: u32) {
    if code < 0x1_0000 {
        out.push(code as u16);
    } else {
        let rest = code - 0x1_0000;
        out.push(0xD800 + (rest >> 10) as u16);
        out.push(0xDC00 + (rest & 0x3FF) as u16);
    }
}

fn xml_attr(tag: &[u16], name: &str) -> Result<Option<Vec<u16>>, JsError> {
    let attribute: RegExp = fixed_re(&format!(r#"\b{name}="([^"]*)""#), "");
    match exec(&attribute, tag)? {
        Some(found) => match group(&found, tag, 1) {
            Some(value) => Ok(Some(xml_text(&value)?)),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

fixed!(COUNTERS, r"<Counters\b([^>]*?)\/?>", "");
fixed!(
    UNIT_TEST_RESULT,
    r"<UnitTestResult\b([^>]*?)(?:\/>|>([\s\S]*?)<\/UnitTestResult>)",
    "g"
);
fixed!(MESSAGE, r"<Message>([\s\S]*?)<\/Message>", "");

/// One report, or `None` when it holds no run summary: a report cut short, or a shape this
/// reader does not know. `None` is "not measured", never "nothing failed".
///
/// # Errors
/// The matcher's own limits.
pub fn parse_trx_report(xml: &str) -> Result<Option<TrxReport>, JsError> {
    let xml = units(xml);
    let Some(counters) = exec(&COUNTERS, &xml)?.and_then(|found| group(&found, &xml, 1)) else {
        return Ok(None);
    };
    let count = |name: &str| -> Result<f64, JsError> {
        let value = match xml_attr(&counters, name)? {
            Some(text) => to_number(&lossy(&text)),
            None => 0.0,
        };
        Ok(if value.is_finite() { value } else { 0.0 })
    };
    let total = count("total")?;
    let passed = count("passed")?;
    let failed = count("failed")? + count("error")? + count("timeout")? + count("aborted")?;
    // A skipped test is counted in `total` and nowhere else, so the skips are what is left.
    let skipped = (total - passed - failed).max(0.0);

    let mut failures = Vec::new();
    let results: Vec<Match> = sb_js::jsre::match_all(&xml, &UNIT_TEST_RESULT)?;
    for found in results {
        let head = group(&found, &xml, 1).unwrap_or_default();
        let Some(outcome) = xml_attr(&head, "outcome")? else {
            continue;
        };
        if !FAILED_OUTCOMES.contains(&lossy(&outcome).as_str()) {
            continue;
        }
        let body = group(&found, &xml, 2).unwrap_or_default();
        let message = exec(&MESSAGE, &body)?.and_then(|m| group(&m, &body, 1));
        let name = xml_attr(&head, "testName")?
            .map_or_else(|| JsString::from("(unnamed test)"), JsString::from_units);
        let error_message = match message {
            Some(message) => Some(JsString::from_units(
                sb_js::trim_units(&xml_text(&message)?).to_vec(),
            )),
            None => None,
        };
        failures.push(FailedTest {
            name,
            error_message,
        });
    }
    Ok(Some(TrxReport {
        summary: TestSummary {
            total,
            passed,
            failed,
            skipped,
        },
        failures,
    }))
}

/// Every report under `dir`, one per test project and target framework.
pub(crate) async fn read_trx_reports(dir: String) -> Result<(Vec<TrxReport>, u32), JsError> {
    let listed = ready(sb_js::dir::read_dir_recursive(&dir)).await;
    // Never created: no test host ran.
    let Ok(listed) = listed else {
        return Ok((Vec::new(), 0));
    };
    let names: Vec<String> = listed
        .iter()
        .map(|found| found.relative.to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".trx"))
        .collect();
    let mut reports = Vec::new();
    let mut unreadable = 0;
    for name in names {
        let xml = ready(fsx::read_utf8(&path::join(&[&dir, &name])))
            .await
            .unwrap_or_default();
        match parse_trx_report(&xml)? {
            Some(report) => reports.push(report),
            None => unreadable += 1,
        }
    }
    Ok((reports, unreadable))
}
