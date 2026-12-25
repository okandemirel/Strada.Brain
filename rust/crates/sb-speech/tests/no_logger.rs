//! The held-out cases of a program that has not made its logger yet, which is why they have a
//! process of their own.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod support;

use std::path::Path;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, load, object, replay};
use sb_speech::agents::tools::speech_to_text::{SpeechError, SpeechToTextTool};
use sb_speech::core::incoming_audio_transcription::{
    AudioServices, transcribe_incoming_audio_message,
};
use support::run::engine;
use support::{
    Script, bytes, field, items, message_of, net, shown_answer, shown_message, shown_text, text,
};

fn run(case: &Case) -> Outcome {
    let script = Script::new(case.input.clone());
    let mut vars = vec![("HOME".to_owned(), "/nowhere".to_owned())];
    for (name, value) in script.spec("vars").as_object().unwrap().iter() {
        vars.push((name.to_string_lossy(), text(value).unwrap()));
    }
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (&**k, &**v)).collect();
    let engine = engine(&script, &vars);
    let calls = items(&script.spec("calls"));
    let results = sb_rt::run(async move {
        let mut results = Vec::new();
        for call in calls {
            let outcome: Result<Value, SpeechError> = if call.get("audio").is_some() {
                let mime = text(&field(&call, "mime")).unwrap();
                let audio = bytes(&field(&call, "audio"));
                engine.transcribe_local(&audio, &mime).await.map(shown_text)
            } else if let Some(input) = call.get("input").and_then(Value::as_object) {
                let context = ToolContext {
                    project_path: "/nowhere/proj".to_owned(),
                    ..ToolContext::default()
                };
                SpeechToTextTool::new(net(&script), "invented-openai-key")
                    .execute_value(input, &context)
                    .await
                    .map(shown_answer)
            } else {
                let services = AudioServices {
                    engine: engine.clone(),
                    net: net(&script),
                };
                let project = "/nowhere/proj".to_owned();
                transcribe_incoming_audio_message(services, message_of(&call), project)
                    .await
                    .map(shown_message)
            };
            results.push(match outcome {
                Ok(value) => object([("ok", value)]),
                Err(error) => object([("threw", Value::String(error.message_js()))]),
            });
        }
        results
    });
    Outcome::Ok(Value::Array(results.unwrap()))
}

#[test]
fn every_entry_point_without_a_logger() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-speech/W7-SPCH/heldout.json");
    let mut cases = load(&path).unwrap();
    cases.retain(|case| case.op == "noLogger");
    // The results; the folders a recording names in its events are not here.
    for case in &mut cases {
        let Outcome::Ok(recorded) = &case.expect else {
            panic!("{} was not recorded", case.name)
        };
        case.expect = Outcome::Ok(field(&field(recorded, "outcome"), "ok"));
    }
    assert_eq!(cases.len(), 5);
    let report = replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}
