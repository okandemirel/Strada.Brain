//! F3-DIFF item 2: the workload scores of context windows whose `Math.log10` shows in them, as
//! recorded by `rust/fixtures/sb-providers/F3-DIFF/record-score.ts`.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_knowledge::*;

#[test]
fn a_context_window_scores_as_in_node() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/F3-DIFF/score-cases.json");
    let fixture = json::parse(&sb_replay::read_to_string(file).unwrap()).unwrap();
    let cases = fixture.get("cases").and_then(Value::as_array).unwrap();
    assert!(cases.len() >= 30);
    let mut wrong = Vec::new();
    for case in cases {
        let window = case
            .get("in")
            .and_then(|i| i.get("window"))
            .and_then(Value::as_number)
            .unwrap();
        let caps = ProviderCapabilitySnapshot {
            context_window: Some(window),
            ..ProviderCapabilitySnapshot::default()
        };
        let snapshot = get_provider_intelligence_snapshot(
            "nobody",
            None,
            None,
            Some(CapabilityView::Snapshot(&caps)),
            None,
            None,
        );
        let want = case.get("ok").and_then(Value::as_object).unwrap();
        for (name, score) in want.iter() {
            let name = name.to_string_lossy();
            let workload = PROVIDER_WORKLOADS
                .into_iter()
                .find(|w| w.as_str() == name)
                .unwrap();
            let got = snapshot.workload_score(workload);
            if got.to_bits() != score.as_number().unwrap().to_bits() {
                wrong.push(format!("{window} {name}: {score:?} {got}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
