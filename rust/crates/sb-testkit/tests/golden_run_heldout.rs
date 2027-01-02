//! Golden runs of scripts that no file of the original holds (`heldout-scripts.json`), compared
//! with a recording of the original walking the same scripts (`heldout-record.ts`).
#![allow(clippy::unwrap_used)]

mod golden_support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{StopReason, ToolCall};
use sb_js::json::{Object, Value, parse};
use sb_js::{JsString, Regex};
use sb_testkit::tests::helpers::golden_run_edges::{
    Reply, Step, scripted_provider_registry, scripted_seat, text_of,
};
use sb_testkit::tests::helpers::golden_run_harness::{
    GoldenRequest, golden_test, repository, run_golden, settled_when_answered,
};
use sb_testkit::tests::helpers::mock_provider::PartialResponse;

fn text(of: &Object, member: &str) -> Option<String> {
    Some(of.get(member)?.as_str()?.to_string_lossy())
}

/// `{{text*n}}` is the text n times over.
fn expand(source: &str) -> String {
    let mut pattern = Regex::new("\\{\\{(.+?)\\*(\\d+)\\}\\}", "gu").unwrap();
    pattern
        .replace_with(source, |found| {
            let part = |at: usize| found.groups[at].clone().unwrap();
            part(1).repeat(part(2).parse().unwrap())
        })
        .unwrap()
}

fn step(source: &Object) -> Step {
    let reply = match text(source, "error") {
        Some(error) => Reply::Fail(AppError::new(error)),
        None => {
            let calls = source.get("calls").and_then(Value::as_array);
            Reply::Answer(PartialResponse {
                text: Some(JsString::from(
                    text(source, "text").unwrap_or_default().as_str(),
                )),
                stop_reason: Some(match calls {
                    Some(_) => StopReason::ToolUse,
                    None => StopReason::EndTurn,
                }),
                tool_calls: Some(
                    calls
                        .into_iter()
                        .flatten()
                        .map(|call| {
                            let call = call.as_object().unwrap();
                            ToolCall {
                                id: call.get("id").unwrap().clone(),
                                name: text(call, "name").unwrap().into(),
                                input: call.get("input").unwrap().clone(),
                                provider_metadata: None,
                            }
                        })
                        .collect(),
                ),
                usage: None,
            })
        }
    };
    let holds = text(source, "holds");
    let mut step = Step::new(
        &text(source, "step").unwrap(),
        move |call| {
            let holds = holds.as_ref()?;
            let ends = [call.messages.first(), call.messages.last()];
            let found = ends
                .iter()
                .any(|end| text_of(*end).to_string_lossy().contains(holds.as_str()));
            (!found).then(|| format!("neither end of the talk holds \"{holds}\""))
        },
        reply,
    );
    step.seat = text(source, "seat");
    step
}

/// Walks the script `name` and compares what the run left with the original's.
fn heldout(test: &str, name: &'static str) {
    golden_test(test, move || async move {
        let path = repository().join("rust/fixtures/sb-testkit/W10-ITG2/heldout-scripts.json");
        let scripts = parse(&expand(&std::fs::read_to_string(path).unwrap())).unwrap();
        let scripts = scripts.as_array().unwrap();
        let script = scripts
            .iter()
            .filter_map(Value::as_object)
            .find(|script| text(script, "name").as_deref() == Some(name))
            .unwrap();
        let chain: Option<Vec<String>> =
            script.get("chain").and_then(Value::as_array).map(|seats| {
                let id = |seat: &Value| seat.as_str().unwrap().to_string_lossy();
                seats.iter().map(id).collect()
            });
        match &chain {
            Some(seats) => seats.iter().for_each(|seat| scripted_seat(seat)),
            None => scripted_provider_registry(),
        }
        let steps = script.get("steps").and_then(Value::as_array).unwrap();
        let run = run_golden(GoldenRequest {
            name: name.to_owned(),
            request: text(script, "request").unwrap(),
            script: steps.iter().map(|s| step(s.as_object().unwrap())).collect(),
            chain,
            heartbeat_after_ms: None,
            settled: Rc::new(settled_when_answered),
        })
        .await
        .unwrap();
        golden_support::compare_with("heldout.json", name, &run);
    });
}

macro_rules! heldout {
    ($($test:ident $name:literal)*) => {
        $(#[test]
        fn $test() {
            heldout(stringify!($test), $name);
        })*
    };
}

heldout! {
    three_tool_calls_at_once_one_unknown "astral-short"
    fifty_nine_units_go_to_one_worker "fifty-nine-units"
    sixty_units_of_fewer_characters_ask_the_planner "sixty-units"
    calls_after_the_script_ended_are_described "script-ended"
    a_long_file_and_a_long_answer "long-text"
    a_node_whose_provider_fails_and_whose_review_rejects "parallel-nodes"
    a_chain_of_three_seats "three-seats"
    a_call_on_the_wrong_seat "wrong-seat"
    a_chain_whose_every_key_is_refused "all-refused"
}
