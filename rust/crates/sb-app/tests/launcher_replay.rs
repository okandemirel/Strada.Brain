//! What the launcher tells the app about the source checkout, as
//! `rust/fixtures/sb-app/record-launcher.ts` recorded it from the launcher's own functions.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::json::Value;
use sb_log::runtime_paths::Env;
use sb_replay::{Case, Outcome, assert_replay};

#[test]
fn the_recorded_cases_of_the_launcher_replay_equal() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/launcher.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let input = case.input.as_array().unwrap();
        let args: Vec<String> = input
            .first()
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string_lossy())
            .collect();
        let mut env = Env::new();
        if let Some(value) = input.get(1).and_then(Value::as_str) {
            env.insert("STRADA_SOURCE_CHECKOUT".to_owned(), value.to_string_lossy());
        }
        sb_app::launcher_env(&mut env, "/install", &args, "/cwd");
        Outcome::ok(
            env.get("STRADA_SOURCE_CHECKOUT")
                .map_or(Value::Null, |v| v.as_str().into()),
        )
    });
    assert!(report.total >= 400, "{report}");
}
