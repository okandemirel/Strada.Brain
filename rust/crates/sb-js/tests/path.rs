//! `sb_js::path` against `node:path` (`fixtures/sb-js/record-path.ts`).

use std::path::Path;

use sb_js::json::Value;
use sb_js::path::{self, win32};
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
                path::posix::normalize(p).into(),
                path::posix::dirname(p).into(),
                path::posix::basename(p).into(),
                path::posix::extname(p).into(),
                path::posix::is_absolute(p).into(),
            ])),
            ("parts", [cwd, parts @ ..]) => {
                let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
                strings([
                    path::posix::join(&parts),
                    path::posix::resolve(&parts, || cwd.clone()),
                ])
            }
            (op, _) => Outcome::error("unknown", op),
        }
    });
    assert_eq!(report.total, 2531);
}

#[test]
fn does_what_node_path_win32_does() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/path-win32.json");
    let report = assert_replay(&fixture, |case| {
        let mut args = texts(case);
        // `resolve` of nothing hands `process.cwd()` back as it is on Windows, where elsewhere it
        // turns the `/`: the recording is of the latter. The cwd is written `\` where that shows
        // (elsewhere it keeps its `/`, which drive-relative parts are judged by).
        if cfg!(windows) && args[0].starts_with('/') {
            let nothing = |p: &String| p.is_empty() || p == ".";
            let of_no_drive = |p: &String| p.as_bytes().get(1) != Some(&b':');
            let shows = args[0] == "/"
                || (case.op == "rel"
                    && args.len() == 3
                    && ((nothing(&args[1]) && of_no_drive(&args[2]))
                        || (nothing(&args[2]) && of_no_drive(&args[1]))));
            if shows && matches!(case.op.as_str(), "parts" | "rel") {
                args[0] = args[0].replace('/', "\\");
            }
        }
        let list = |values: Vec<Value>| Outcome::Ok(Value::Array(values));
        match (case.op.as_str(), args.as_slice()) {
            ("one", [p]) => list(vec![
                win32::normalize(p).into(),
                win32::dirname(p).into(),
                win32::basename(p).into(),
                win32::extname(p).into(),
                win32::is_absolute(p).into(),
            ]),
            ("parts", [cwd, parts @ ..]) => {
                let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
                list(vec![
                    win32::join(&parts).into(),
                    win32::resolve(&parts, || cwd.clone()).into(),
                ])
            }
            ("rel", [cwd, from, to]) => list(vec![
                win32::relative(from, to, || cwd.clone()).into(),
                win32::to_namespaced_path(to, || cwd.clone()).into(),
            ]),
            (op, _) => Outcome::error("unknown", op),
        }
    });
    assert_eq!(report.total, 10000);
}
