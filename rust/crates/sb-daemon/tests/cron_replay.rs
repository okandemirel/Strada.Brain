//! `croner` as the daemon calls it, against what the original answered (`cron.ts`).

mod common;

use sb_daemon::croner::{Cron, CronError};
use sb_daemon::daemon::triggers::trigger_utils::{CATCH_UP_WINDOW_MS, is_occurrence_due};
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, object, to_number};

fn thrown(error: CronError) -> Outcome {
    Outcome::error(error.name, error.message)
}

fn text(input: &Object, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

fn at(input: &Object, key: &str) -> f64 {
    input.get(key).map_or(f64::NAN, to_number)
}

fn look(expression: &str, zone: Option<&str>, from: f64) -> Result<Value, CronError> {
    let cron = Cron::new(expression, zone)?;
    let mut runs = Vec::new();
    let mut after = from;
    for _ in 0..5 {
        let Some(run) = cron.next_run(after)? else {
            break;
        };
        runs.push(run);
        after = run;
    }
    let matches = cron.matches(from)?;
    let first = match runs.first() {
        Some(run) => Value::Bool(cron.matches(*run)?),
        None => Value::Null,
    };
    Ok(object([
        ("match", matches.into()),
        (
            "runs",
            Value::Array(runs.into_iter().map(Value::from).collect()),
        ),
        ("matchFirst", first),
    ]))
}

fn run(case: &Case) -> Outcome {
    let input = case.input.as_object().expect("an object");
    let expression = text(input, "expression").unwrap_or_default();
    let zone = text(input, "timezone");
    let result = match case.op.as_str() {
        "cron" => look(&expression, zone.as_deref(), at(input, "from")),
        "due" => Cron::new(&expression, zone.as_deref()).and_then(|cron| {
            is_occurrence_due(
                &cron,
                at(input, "last"),
                at(input, "now"),
                CATCH_UP_WINDOW_MS,
            )
            .map(Value::Bool)
        }),
        other => panic!("unknown operation {other}"),
    };
    result.map_or_else(thrown, Outcome::Ok)
}

#[test]
fn every_look_answers_as_croner_does() {
    if common::in_zone("Europe/Istanbul", "every_look_answers_as_croner_does") {
        assert_replay(&common::fixture("cron.json"), run);
    }
}
