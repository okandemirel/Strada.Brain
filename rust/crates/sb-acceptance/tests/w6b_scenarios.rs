//! `src/campaign/playthrough-scenarios.test.ts`.

#![allow(clippy::unwrap_used)]

mod w6b;

use sb_acceptance::campaign::playthrough_scenarios::*;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use w6b::*;

type Results = Vec<PlaythroughScenarioResult>;

fn exists(_: &JsString, _: Option<&JsString>) -> bool {
    true
}

fn parse_with(rows: Option<&Value>, count: Option<f64>) -> Results {
    let disk = ScenarioEvidenceOnDisk {
        frames_on_disk: Some(4.0),
        artifact_exists: Some(&exists),
    };
    let count = count.map(Value::Number);
    parse_playthrough_scenarios(rows, count.as_ref(), &disk)
}

fn parse(rows: &[Value]) -> Results {
    parse_with(Some(&Value::Array(rows.to_vec())), Some(4.0))
}

fn value(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// `{ ...row, ...patch }`; an `Undefined` in the patch is an `undefined` property.
fn patched(row: &Value, patch: &[(&str, Value)]) -> Value {
    let Value::Object(object) = row else {
        panic!("a row is an object")
    };
    let mut object: Object = object.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (key, v) in patch {
        object.insert(*key, v.clone());
    }
    Value::Object(object)
}

fn reached() -> Vec<Value> {
    let rows = [
        r#"{"id":"menu-to-game","fromState":"Menu","toState":"Playing"}"#,
        r#"{"id":"win","outcome":"Won","reachedOutcome":true}"#,
        r#"{"id":"lose","outcome":"Lost","reachedOutcome":true}"#,
        r#"{"id":"save-load","saveCompleted":true,"loadCompleted":true,"artifact":"Recordings/playthrough/save-slot-1.json","saveId":"slot-1","loadedSaveId":"slot-1","savedStateHash":"state-a","loadedStateHash":"state-a"}"#,
        r#"{"id":"scene-transition","transitionCompleted":true,"fromScene":"Home","toScene":"Level"}"#,
    ];
    rows.iter()
        .map(|r| {
            patched(
                &value(r),
                &[
                    ("startAccepted", Value::Bool(true)),
                    ("reached", Value::Bool(true)),
                    ("actions", Value::Number(2.0)),
                    ("frames", value(r#"{"before":0,"after":1}"#)),
                ],
            )
        })
        .collect()
}

fn all(rows: &[Value], patch: &[(&str, Value)]) -> Vec<Value> {
    rows.iter().map(|r| patched(r, patch)).collect()
}

fn every(results: &Results, status: &str) -> bool {
    results.iter().all(|r| r.status.as_str() == status)
}

fn pairs(results: &Results) -> Vec<(&str, &str)> {
    results
        .iter()
        .map(|r| (r.id.as_str(), r.status.as_str()))
        .collect()
}

const IDS: [&str; 5] = [
    "menu-to-game",
    "win",
    "lose",
    "save-load",
    "scene-transition",
];

#[test]
fn reached_requires_each_observation_and_ordered_frames() {
    let reached = reached();
    assert_eq!(pairs(&parse(&reached)), IDS.map(|i| (i, "reached")));
    let contradictions = [
        patched(&reached[0], &[("fromState", "Playing".into())]),
        patched(&reached[1], &[("outcome", "Lost".into())]),
        patched(&reached[2], &[("reachedOutcome", false.into())]),
        patched(&reached[3], &[("loadedStateHash", "different".into())]),
        patched(&reached[4], &[("toScene", "Home".into())]),
    ];
    assert!(every(&parse(&contradictions), "not-reached"));
    let rows = Value::Array(reached.clone());
    for count in [None, Some(0.0), Some(1.0)] {
        assert!(every(&parse_with(Some(&rows), count), "not-reached"));
    }
    let frames = |text: &str| ("frames", value(text));
    for patch in [
        ("reached", Value::Bool(false)),
        ("startAccepted", Value::Undefined),
        ("actions", Value::Number(0.0)),
        ("frames", Value::Undefined),
        frames(r#"{"before":0,"after":0}"#),
        frames(r#"{"before":2,"after":1}"#),
        frames(r#"{"before":0,"after":4}"#),
    ] {
        assert!(every(&parse(&all(&reached, &[patch])), "not-reached"));
    }
    for field in [
        "saveCompleted",
        "loadCompleted",
        "saveId",
        "loadedSaveId",
        "savedStateHash",
        "loadedStateHash",
    ] {
        let rows = [patched(&reached[3], &[(field, Value::Undefined)])];
        assert_eq!(parse(&rows)[3].status.as_str(), "not-reached");
    }
    let other = [patched(&reached[3], &[("loadedSaveId", "slot-2".into())])];
    assert_eq!(parse(&other)[3].status.as_str(), "not-reached");
    let stayed = [patched(
        &reached[4],
        &[("transitionCompleted", false.into())],
    )];
    assert_eq!(parse(&stayed)[4].status.as_str(), "not-reached");
}

#[test]
fn refused_overrides_a_reached_claim() {
    let reached = reached();
    for patch in [
        ("startAccepted", Value::Bool(false)),
        ("outcome", Value::from("Refused")),
        ("missing", Value::from("driver cannot load")),
    ] {
        assert!(every(&parse(&all(&reached, &[patch])), "refused"));
    }
}

#[test]
fn absent_scenarios_are_not_measured_by_name() {
    let reached = reached();
    let raws = [
        None,
        Some(Value::Null),
        Some(value("{}")),
        Some(value("[]")),
        Some(value(r#"[null,42,[],{"id":"unknown"}]"#)),
    ];
    for raw in &raws {
        assert_eq!(
            pairs(&parse_with(raw.as_ref(), Some(4.0))),
            IDS.map(|i| (i, "not-measured"))
        );
    }
    assert_eq!(parse(&reached[1..2])[0].status.as_str(), "not-measured");
}

#[test]
fn only_whole_numbers_and_absent_fields_stay_absent() {
    let reached = reached();
    for invalid in [
        Value::Number(0.5),
        Value::Number(-1.0),
        Value::from("2"),
        Value::Null,
        value("{}"),
        Value::Number(f64::INFINITY),
        Value::Number(f64::NAN),
        Value::Number(9_007_199_254_740_992.0),
    ] {
        let frames = patched(
            &value("{}"),
            &[("before", invalid.clone()), ("after", invalid.clone())],
        );
        let row = patched(
            &reached[1],
            &[("actions", invalid.clone()), ("frames", frames)],
        );
        let results = parse(&[row]);
        assert_eq!(results[1].status.as_str(), "not-reached");
        let evidence = results[1].evidence.as_ref().unwrap();
        assert_eq!(evidence.actions, None);
        let frames = evidence.frames.unwrap();
        assert_eq!((frames.before, frames.after), (None, None));
        let rows = Value::Array(reached[1..2].to_vec());
        let disk = ScenarioEvidenceOnDisk {
            frames_on_disk: Some(4.0),
            artifact_exists: Some(&exists),
        };
        let counted = parse_playthrough_scenarios(Some(&rows), Some(&invalid), &disk);
        assert_eq!(counted[1].status.as_str(), "not-reached");
    }
    let results = parse(&[value(r#"{"id":"win","frames":{}}"#)]);
    let absent = results[1].evidence.as_ref().unwrap();
    assert_eq!(absent.actions, None);
    let frames = absent.frames.unwrap();
    assert_eq!((frames.before, frames.after), (None, None));
    let results = parse(&[value(
        r#"{"id":"win","actions":0,"frames":{"before":0,"after":0}}"#,
    )]);
    let zero = results[1].evidence.as_ref().unwrap();
    assert_eq!(zero.actions, Some(0.0));
    let frames = zero.frames.unwrap();
    assert_eq!((frames.before, frames.after), (Some(0.0), Some(0.0)));
}

#[test]
fn hostile_values_are_not_coerced() {
    let reached = reached();
    let hostile = value(r#"{"toString":null,"valueOf":null}"#);
    let _ = parse(&[
        hostile.clone(),
        Value::Null,
        Value::Number(3.0),
        patched(&value("{}"), &[("id", hostile.clone())]),
    ]);
    let fields = [
        "outcome",
        "missing",
        "reason",
        "fromState",
        "toState",
        "fromScene",
        "toScene",
        "saveId",
        "loadedSaveId",
        "savedStateHash",
        "loadedStateHash",
    ];
    let with = |v: &Value| patched(&reached[1], &fields.map(|f| (f, v.clone())));
    let _ = parse(&[with(&hostile)]);
    for v in [
        hostile.clone(),
        Value::Number(123.0),
        Value::Bool(false),
        Value::from("   "),
    ] {
        let results = parse(&[with(&v)]);
        assert_eq!(results[1].status.as_str(), "not-reached");
        let written = scenario_out(&results[1]);
        let evidence = at(&written, "evidence");
        for field in fields {
            assert!(evidence.get(field).is_none(), "{field}");
        }
    }
    for field in ["startAccepted", "reached", "reachedOutcome"] {
        let row = patched(&reached[1], &[(field, "true".into())]);
        assert_eq!(parse(&[row])[1].status.as_str(), "not-reached");
    }
}

#[test]
fn duplicate_ids_cannot_cherry_pick_a_success() {
    let reached = reached();
    let twice = [reached[1].clone(), reached[1].clone()];
    assert_eq!(parse(&twice)[1].status.as_str(), "not-reached");
    let refused = [
        reached[1].clone(),
        value(r#"{"id":"win","startAccepted":false}"#),
    ];
    assert_eq!(parse(&refused)[1].status.as_str(), "refused");
}

#[test]
fn maps_only_supported_whole_requirements() {
    let reached = reached();
    let ids = |text: &str| -> Vec<&str> {
        scenarios_for_requirement(&JsString::from(text))
            .unwrap()
            .iter()
            .map(|i| i.as_str())
            .collect()
    };
    let cases: [(&str, &[&str]); 11] = [
        ("Menu → game", &["menu-to-game"]),
        ("The player must win the game.", &["win"]),
        ("Lose", &["lose"]),
        ("Save and load progress", &["save-load"]),
        ("Transition between scenes", &["scene-transition"]),
        ("Win; lose", &["win", "lose"]),
        ("All tests pass", &[]),
        ("Window layout", &[]),
        ("Win with every beacon lit", &[]),
        ("Win; cloud leaderboards", &[]),
        ("", &[]),
    ];
    for (requirement, expected) in cases {
        assert_eq!(ids(requirement), expected, "{requirement}");
    }
    let shown = |requirement: &str, verdict: Option<&ScenarioPlaythroughEvidence>| {
        is_requirement_shown_by_playthrough(&JsString::from(requirement), verdict).unwrap()
    };
    let mut won = verdict_evidence(&value(r#"{"found":true,"ok":true}"#));
    won.scenarios = Some(parse(&reached[1..2]));
    assert!(shown("Win", Some(&won)));
    for requirement in [
        "Lose",
        "Save and load progress",
        "Menu → game",
        "Scene transition",
        "Win; lose",
        "Win with every beacon lit",
        "All tests pass",
    ] {
        assert!(!shown(requirement, Some(&won)), "{requirement}");
    }
    let mut both = won.clone();
    both.scenarios = Some(parse(&reached));
    assert!(shown("Win; lose", Some(&both)));
    let changed = |change: &dyn Fn(&mut ScenarioPlaythroughEvidence)| {
        let mut v = won.clone();
        change(&mut v);
        v
    };
    let refused = parse(&[patched(&reached[1], &[("startAccepted", false.into())])]);
    let verdicts = [
        None,
        Some(verdict_evidence(&value(r#"{"found":false}"#))),
        Some(changed(&|v| v.evidence.ok = Some(false))),
        Some(changed(&|v| v.evidence.found = false)),
        Some(changed(&|v| v.evidence.stale = Some(true))),
        Some(changed(&|v| v.evidence.unreadable = Some(true))),
        Some(verdict_evidence(&value(r#"{"found":true,"ok":true}"#))),
        Some(changed(&|v| v.scenarios = Some(refused.clone()))),
    ];
    for verdict in &verdicts {
        assert!(!shown("Win", verdict.as_ref()));
    }
}
