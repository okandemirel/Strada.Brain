//! Where the engine gives up and where Node's does, on inputs of millions of units
//! (`fixtures/sb-js/record-regex-depth.ts`). The port counts its own backtracking frames, not
//! V8's stack entries, so the two differ by the shape of the pattern. Each difference is listed
//! here with what the port does, so that neither a regression nor a change of depth goes unseen.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::json::Value;
use sb_js::jsre;
use sb_replay::{Case, Outcome, load, object};

/// What the port does where Node does otherwise.
#[derive(Clone, Copy)]
enum Port {
    /// A `RangeError`, where Node matches.
    Throws,
    /// A match of this many units from the start, where Node throws a `RangeError`.
    Matches(usize),
}

const DIFFERENCES: [(&str, Port); 10] = [
    ("test names x 3000000", Port::Throws),
    ("names content x 3000000", Port::Throws),
    ("unity path, many folders x 3000000", Port::Throws),
    ("unity path, many folders x 8000000", Port::Throws),
    ("user path x 6000000", Port::Throws),
    ("user path, escapes x 6000000", Port::Throws),
    ("leading dot slashes x 3500000", Port::Matches(7_000_000)),
    ("leading dot slashes x 4500000", Port::Matches(9_000_000)),
    ("quoted strings x 8600000", Port::Matches(8_600_002)),
    ("quoted strings x 9000000", Port::Matches(9_000_002)),
];

fn found(index: usize, length: usize) -> Outcome {
    Outcome::Ok(object([
        ("index", (index as f64).into()),
        ("length", (length as f64).into()),
    ]))
}

fn overflow() -> Outcome {
    Outcome::error("RangeError", "Maximum call stack size exceeded")
}

fn run(case: &Case) -> Outcome {
    let text = |key: &str| case.input.get(key).and_then(Value::as_str).unwrap().clone();
    let repeats = case
        .input
        .get("repeats")
        .and_then(Value::as_number)
        .unwrap();
    let mut input = text("prefix").units().to_vec();
    input.extend(text("unit").units().repeat(repeats as usize));
    input.extend_from_slice(text("suffix").units());
    let mut re =
        jsre::RegExp::new(text("source").units(), &text("flags").to_string_lossy()).unwrap();
    match re.try_exec(&input) {
        Ok(Some(m)) => found(m.index, m.as_slice(&input).len()),
        Ok(None) => Outcome::Ok(Value::Null),
        Err(e) => e.into(),
    }
}

/// One test function: a run that gives up holds 128 MiB of frames first.
#[test]
fn long_inputs_give_up_as_in_node_but_for_the_listed_ones() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/regex-depth.json");
    let cases = load(&fixture).unwrap();
    assert_eq!(cases.len(), 29);
    let mut listed = 0;
    for case in &cases {
        let difference = DIFFERENCES.iter().find(|(name, _)| *name == case.name);
        let want = match difference {
            None => case.expect.clone(),
            Some((_, port)) => {
                listed += 1;
                let want = match port {
                    Port::Throws => overflow(),
                    Port::Matches(length) => found(0, *length),
                };
                // An entry says how Node differs, so it cannot outlive the difference.
                match port {
                    Port::Throws => assert!(matches!(case.expect, Outcome::Ok(_)), "{}", case.name),
                    Port::Matches(_) => assert_eq!(case.expect, overflow(), "{}", case.name),
                }
                want
            }
        };
        assert_eq!(run(case), want, "{}", case.name);
    }
    assert_eq!(listed, DIFFERENCES.len());
}
