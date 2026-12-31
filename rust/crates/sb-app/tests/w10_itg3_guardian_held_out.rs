//! The guardian's compile rung on tool answers `real-tree-verifier.test.ts` does not try
//! (`fixtures/sb-app/W10-ITG3/guardian-held-out.ts`).

#![allow(clippy::unwrap_used)]

mod w10_boot3_support;

use std::path::Path;

use sb_app::core::bootstrap_stages::stage_runtime::guardian_wiring::make_guardian_verify;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome};
use w10_boot3_support::{Fake, run, shared};

fn answer(case: &Case) -> Outcome {
    let content = case.input.get("content").unwrap().as_str().cloned();
    let is_error = case.input.get("isError").unwrap().as_bool();
    let tool = match content {
        Some(_) => "unity_verify_change",
        None => "unity_verify",
    };
    let (fake, tools) = shared(Fake::new(&[tool], move |_| {
        (content.clone().expect("not asked"), is_error)
    }));
    let verify = make_guardian_verify(tools);
    let answer = run(async move { verify("/invented/project".to_owned()).await }).unwrap();
    assert_eq!(
        fake.inputs().len(),
        usize::from(tool == "unity_verify_change")
    );
    let mut out = Object::new();
    out.insert("ok", Value::Bool(answer.ok));
    if let Some(ran) = answer.ran {
        out.insert("ran", Value::Bool(ran));
    }
    out.insert("detail", Value::String(answer.detail));
    Outcome::ok(Value::Object(out))
}

#[test]
fn the_compile_rung_reads_the_tool_s_words_as_the_original() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-ITG3/guardian-held-out.json");
    sb_replay::assert_replay(&path, answer);
}
