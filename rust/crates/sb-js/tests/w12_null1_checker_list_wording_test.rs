//! W12-NULL1, checker: how a list is printed and how it is joined, over lists made at random and
//! replayed against Node (`fixtures/sb-agent/W12-NULL1/checker/list-wording.ts`).

#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, inspect_value, template_js};
use sb_replay::Outcome;

/// What a fixture writes for a number JSON cannot hold.
fn revive(value: &Value) -> Value {
    match value {
        Value::Object(o) if o.get("$js").is_some() => Value::Number(sb_replay::to_number(value)),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(key, value)| (key.clone(), revive(value)))
                .collect::<Object>(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(revive).collect()),
        _ => value.clone(),
    }
}

#[test]
fn a_list_is_printed_and_joined_as_node_does_it() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/checker/list-wording.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    assert_eq!(cases.len(), 800);
    let mut differ = Vec::new();
    for case in &cases {
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: {:?}", case.name, case.expect);
        };
        let list = revive(&case.input);
        let got = if case.op == "printed" {
            inspect_value(&list).into()
        } else {
            template_js(&list, &mut DepthGuard::new(1000)).unwrap()
        };
        let want = expected.as_str().unwrap();
        if got != *want {
            let (want, got) = (want.to_string_lossy(), got.to_string_lossy());
            differ.push(format!("{}:\n{want}\n-- port:\n{got}", case.name));
        }
    }
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n====\n")
    );
}
