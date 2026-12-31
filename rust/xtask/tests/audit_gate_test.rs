//! Port of src/tests/unit/audit-gate.test.ts.

#![allow(clippy::unwrap_used)]

mod common;

use sb_js::json::{self, Value};
use xtask::audit_gate::{Verdict, advisory_id, judge_audit, validate_exceptions};

const ADVISORY: &str = "GHSA-aaaa-bbbb-cccc";
const SDK_COPY: &str = "node_modules/chat-sdk/node_modules/parser";

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// An SDK bundling a vulnerable copy, plus (optionally) our own top-level copy.
fn report(nodes: &[&str], severity: &str) -> Value {
    let nodes = nodes
        .iter()
        .map(|n| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(",");
    value(&format!(
        r#"{{"vulnerabilities":{{
        "parser":{{"name":"parser","severity":"{severity}","via":[{{"source":1,"name":"parser","title":"parser can exhaust memory","url":"https://github.com/advisories/{ADVISORY}","severity":"{severity}","range":"<2.0.0"}}],"nodes":[{nodes}]}},
        "chat-sdk":{{"name":"chat-sdk","severity":"{severity}","via":["parser"],"nodes":["node_modules/chat-sdk"]}}}}}}"#
    ))
}

fn exception(project: &str, nodes: &str, reason: &str, expires: &str) -> Value {
    value(&format!(
        r#"{{"project":"{project}","advisory":"{ADVISORY}","nodes":{nodes},"reason":"{reason}","expires":"{expires}"}}"#
    ))
}

const REASON: &str =
    "the SDK bundles a parser release line the advisory covers in full; no SDK release is fixed";

fn usual() -> Value {
    exception(".", &format!("[\"{SDK_COPY}\"]"), REASON, "2026-12-04")
}

fn judge(report: &Value, exceptions: &[Value]) -> Verdict {
    judge_audit(report, exceptions, ".", "2026-11-04", "high").unwrap()
}

#[test]
fn passes_an_advisory_an_exception_covers_at_the_exact_install_path() {
    let v = judge(&report(&[SDK_COPY], "high"), &[usual()]);
    assert!(v.ok);
    assert_eq!(
        v.exempted,
        [format!(
            "{ADVISORY} (parser) at {SDK_COPY} — excepted until 2026-12-04"
        )]
    );
}

#[test]
fn fails_the_same_advisory_at_a_path_the_exception_does_not_name_our_own_copy() {
    let v = judge(
        &report(&[SDK_COPY, "node_modules/parser"], "high"),
        &[usual()],
    );
    assert!(!v.ok);
    assert_eq!(
        v.blocking,
        [format!(
            "high {ADVISORY} (parser) at node_modules/parser: parser can exhaust memory"
        )]
    );
}

#[test]
fn fails_once_the_exception_has_expired() {
    let expired = exception(".", &format!("[\"{SDK_COPY}\"]"), REASON, "2026-11-03");
    let v = judge(&report(&[SDK_COPY], "high"), &[expired]);
    assert!(!v.ok);
    assert!(v.blocking[0].contains("its exception expired on 2026-11-03"));
}

#[test]
fn does_not_let_one_projects_exception_cover_another_project() {
    let portal = exception(
        "web-portal",
        &format!("[\"{SDK_COPY}\"]"),
        REASON,
        "2026-12-04",
    );
    assert!(!judge(&report(&[SDK_COPY], "high"), &[portal]).ok);
}

#[test]
fn judges_the_advisory_not_the_packages_that_merely_depend_on_it() {
    // chat-sdk's own entry is a dependency path ("parser"); it adds no finding.
    assert!(judge(&report(&[], "high"), &[]).ok);
}

#[test]
fn ignores_advisories_below_high_as_npm_audit_audit_level_high_does() {
    assert!(judge(&report(&["node_modules/parser"], "moderate"), &[]).ok);
}

#[test]
fn reports_an_exception_the_audit_no_longer_needs() {
    let v = judge(&value(r#"{"vulnerabilities":{}}"#), &[usual()]);
    assert!(v.ok);
    assert_eq!(v.stale, [format!("{ADVISORY} ({SDK_COPY})")]);
}

#[test]
fn refuses_an_exception_without_a_reason_an_expiry_or_the_paths_it_covers() {
    let check = |e: Value| validate_exceptions(&Value::Array(vec![e]));
    let nodes = format!("[\"{SDK_COPY}\"]");
    assert_eq!(check(usual()), [] as [String; 0]);
    assert_eq!(
        check(exception(".", &nodes, "because", "2026-12-04")),
        ["exception #1: reason must say why, in a sentence or more"]
    );
    assert_eq!(
        check(exception(".", &nodes, REASON, "soon")),
        ["exception #1: expires must be YYYY-MM-DD"]
    );
    assert_eq!(
        check(exception(".", "[]", REASON, "2026-12-04")),
        ["exception #1: nodes must name the install paths it covers"]
    );
}

#[test]
fn names_an_advisory_by_its_ghsa_id() {
    let via = value(r#"{"url":"https://github.com/advisories/GHSA-mrhx-c7xc-m3w5"}"#);
    assert_eq!(advisory_id(&via).unwrap(), "GHSA-mrhx-c7xc-m3w5");
}

#[test]
fn the_repositorys_own_exceptions_file_is_well_formed_and_every_entry_expires() {
    let file = common::repository().join("scripts/ci/audit-exceptions.json");
    let entries = value(&std::fs::read_to_string(file).unwrap());
    assert_eq!(validate_exceptions(&entries), [] as [String; 0]);
    for e in entries.as_array().unwrap() {
        let text = |key: &str| e.get(key).unwrap().as_str().unwrap().to_string_lossy();
        assert!(text("expires") > text("added"));
    }
}
