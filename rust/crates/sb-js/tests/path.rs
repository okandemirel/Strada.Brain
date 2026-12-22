//! `sb_js::path` against `node:path` (`fixtures/sb-js/record-path.ts`).

use std::path::Path;

use sb_js::json::Value;
use sb_js::path;
use sb_replay::{Case, Outcome, assert_replay};

fn texts(case: &Case) -> Vec<String> {
    case.input
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(|v| {
            v.as_str()
                .unwrap_or_else(|| panic!("{}: not a string", case.name))
                .to_string_lossy()
        })
        .collect()
}

#[test]
fn does_what_node_path_does() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/path.json");
    let report = assert_replay(&fixture, |case| {
        let args = texts(case);
        let strings = |list: [String; 2]| {
            Outcome::Ok(Value::Array(list.into_iter().map(Value::from).collect()))
        };
        match (case.op.as_str(), args.as_slice()) {
            ("one", [p]) => Outcome::Ok(Value::Array(vec![
                path::normalize(p).into(),
                path::dirname(p).into(),
                path::basename(p).into(),
                path::extname(p).into(),
                path::is_absolute(p).into(),
            ])),
            ("parts", [cwd, parts @ ..]) => {
                let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
                strings([path::join(&parts), path::resolve(&parts, || cwd.clone())])
            }
            (op, _) => Outcome::error("unknown", op),
        }
    });
    assert_eq!(report.total, 2531);
}
