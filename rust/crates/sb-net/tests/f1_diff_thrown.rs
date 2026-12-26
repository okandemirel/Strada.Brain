//! `describeThrown` of fields that hold half a surrogate pair: the cases of
//! `fixtures/sb-net/F1-DIFF/record-thrown.ts`, recorded from the original.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::common::fetch_with_retry::describe_thrown;
use sb_net::net::{ErrorInfo, Thrown};

#[test]
fn half_a_surrogate_pair_is_kept() {
    let cases = json::parse(include_str!("../../../fixtures/sb-net/F1-DIFF/thrown.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let fields = case.get("fields").unwrap();
        let text = |key| fields.get(key).and_then(Value::as_str).cloned();
        let thrown = Thrown::Error(Box::new(ErrorInfo {
            name: "Error".to_owned(),
            message: text("message").unwrap_or_default(),
            code: fields.get("code").cloned(),
            syscall: text("syscall"),
            hostname: text("hostname"),
            ..ErrorInfo::default()
        }));
        let said: Option<&JsString> = case.get("said").and_then(Value::as_str);
        assert_eq!(Some(&describe_thrown(&thrown)), said);
    }
}
