//! The host of `sb_js::whatwg_url` against Node (`fixtures/sb-js/record-host.ts`).

use std::path::Path;

use sb_js::json::Value;
use sb_js::whatwg_url::parse_url;
use sb_replay::{Case, Outcome, assert_replay};

fn host(name: &str) -> Option<String> {
    parse_url(&format!("http://{name}"), None).map(|url| url.hostname)
}

/// FNV-1a over the bytes.
fn digest(text: &str) -> String {
    let hash = text.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:x}")
}

fn block(from: u32) -> String {
    let mut seen = String::new();
    for c in (from..from + 0x200).filter_map(char::from_u32) {
        for name in [
            format!("{c}"),
            format!("a{c}"),
            format!("{c}a"),
            format!("\u{5d0}{c}"),
            format!("\u{5d0}{c}\u{661}"),
            format!("\u{301}{c}"),
            format!("a{c}\u{323}"),
            format!("\u{628}\u{200c}{c}"),
        ] {
            seen.push_str(host(&name).as_deref().unwrap_or("-"));
            seen.push('\n');
        }
    }
    digest(&seen)
}

#[allow(clippy::disallowed_methods)] // A host is ASCII.
fn run(case: &Case) -> Outcome {
    let args = case.input.as_array().unwrap_or_default();
    let text = |i: usize| {
        let value = args.get(i).and_then(Value::as_str);
        value.expect("a string").to_string_lossy()
    };
    let number = |i: usize| args.get(i).and_then(Value::as_number).expect("a number");
    match case.op.as_str() {
        "block" => Outcome::Ok(block(number(0) as u32).into()),
        "host" => Outcome::Ok(host(&text(0)).map_or(Value::Null, Value::from)),
        "long" => {
            let name = text(0) + &text(1).repeat(number(2) as usize);
            Outcome::Ok(host(&name).map_or(Value::Null, |out| {
                Value::Array(vec![(out.len() as f64).into(), digest(&out).into()])
            }))
        }
        op => Outcome::error("unknown", op),
    }
}

#[test]
fn takes_the_host_names_node_takes() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-js/host.json");
    let report = assert_replay(&fixture, run);
    assert!(report.total > 3500, "{}", report.total);
}
