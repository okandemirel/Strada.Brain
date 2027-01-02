//! `String.prototype.normalize` on the code points a newer Unicode than the pinned Node's would
//! treat differently, against what Node gave.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::json::Value;
use sb_js::unicode::{Form, normalize};
use sb_replay::{Outcome, assert_replay};

#[test]
fn a_code_point_node_has_not_assigned_normalizes_as_in_node() {
    let fixture = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/normalize.json"
    ));
    assert_replay(fixture, |case| {
        let of = |key: &str| case.input.get(key).and_then(Value::as_number).unwrap() as u32;
        let mut out = Vec::new();
        for c in (of("from")..=of("to")).filter_map(char::from_u32) {
            for text in [c.to_string(), format!("a\u{315}{c}\u{300}\u{5ae}")] {
                let forms = [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd]
                    .map(|form| Value::from(normalize(&text, form)));
                out.push(Value::Array(forms.to_vec()));
            }
        }
        Outcome::ok(Value::Array(out))
    });
}
