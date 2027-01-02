//! The recorded table of invented messages (`record-intake.ts`) against the port.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_campaign::campaign::campaign_caption::caption_form;
use sb_campaign::campaign::campaign_intake::{
    CampaignIntent, Request, also_offered, detect_campaign_intent, document_words,
    inline_design_in, is_never_the_design, is_support_document, name_says_design, prose_of,
    speaks_of_the_gdd, turned_away, whole_game_request, without_markup,
};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, object};

fn units(value: &Value, key: &str) -> Vec<u16> {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .units()
        .to_vec()
}

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

fn js(text: &[u16]) -> Value {
    Value::String(JsString::from_units(text.to_vec()))
}

fn decode_base64(text: &str) -> Vec<u8> {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut bits = 0_u32;
    let mut count = 0;
    for byte in text.bytes().filter(|&b| b != b'=') {
        let value = TABLE.iter().position(|&c| c == byte).unwrap() as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

fn message(input: &Value) -> IncomingMessage {
    let attachments = input
        .get("attachments")
        .and_then(Value::as_array)
        .map(|all| {
            all.iter()
                .map(|a| Attachment {
                    r#type: match text_of(a, "type").as_str() {
                        "document" => AttachmentType::Document,
                        "file" => AttachmentType::File,
                        _ => AttachmentType::Image,
                    },
                    name: text_of(a, "name").into(),
                    url: None,
                    data: match (a.get("data"), a.get("b64")) {
                        (Some(data), _) => {
                            Some(data.as_str().unwrap().to_string_lossy().into_bytes())
                        }
                        (None, Some(b64)) => {
                            Some(decode_base64(&b64.as_str().unwrap().to_string_lossy()))
                        }
                        (None, None) => None,
                    },
                    mime_type: None,
                    size: None,
                })
                .collect()
        });
    IncomingMessage {
        channel_type: ChannelType::Cli,
        chat_id: "c".into(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "u1".into(),
        text: JsString::from_units(units(input, "text")),
        attachments,
        reply_to: None,
        reply_token: None,
        timestamp: 0.0,
    }
}

fn with(mut fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.drain(..).collect::<Object>())
}

fn strings<T: AsRef<[u16]>>(all: &[T]) -> Value {
    Value::Array(all.iter().map(|s| js(s.as_ref())).collect())
}

fn intent(intent: Option<CampaignIntent>) -> Value {
    let Some(intent) = intent else {
        return object([("$js", "undefined".into())]);
    };
    match intent {
        CampaignIntent::Idea { idea_text } => with(vec![
            ("kind", "idea".into()),
            ("ideaText", Value::String(idea_text)),
        ]),
        CampaignIntent::GddAttachment {
            gdd_text,
            source_name,
            confirm,
            others,
        } => {
            let mut fields = vec![
                ("kind", "gdd-attachment".into()),
                ("gddText", Value::String(gdd_text)),
                ("sourceName", source_name.clone().into()),
            ];
            if confirm {
                fields.push(("confirm", Value::Bool(true)));
            }
            if let Some(others) = others {
                fields.push((
                    "others",
                    Value::Array(others.iter().map(|o| o.clone().into()).collect()),
                ));
            }
            with(fields)
        }
        CampaignIntent::GddFromDocs { path } => {
            let mut fields = vec![("kind", "gdd-from-docs".into())];
            if let Some(path) = path {
                fields.push(("path", Value::String(path)));
            }
            with(fields)
        }
        CampaignIntent::GddToConfirm { path, others } => {
            let mut fields = vec![("kind", "gdd-to-confirm".into())];
            if let Some(path) = path {
                fields.push(("path", Value::String(path)));
            }
            if let Some(others) = others {
                fields.push((
                    "others",
                    Value::Array(others.into_iter().map(Value::String).collect()),
                ));
            }
            with(fields)
        }
        CampaignIntent::GddUnreadable {
            source_name,
            reason,
        } => with(vec![
            ("kind", "gdd-unreadable".into()),
            ("sourceName", source_name.clone().into()),
            ("reason", reason.as_str().into()),
        ]),
    }
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "intent" => match detect_campaign_intent(&message(input)) {
            Ok(found) => Outcome::Ok(intent(found)),
            Err(err) => Outcome::error("Error", err.to_string()),
        },
        "probe" => {
            let text = units(input, "text");
            let plain = without_markup(&text).unwrap();
            let prose = prose_of(&plain, None).unwrap();
            let request = match whole_game_request(&prose).unwrap() {
                Some(Request::Firm) => "firm",
                Some(Request::Tentative) => "tentative",
                None => "none",
            };
            let inline = inline_design_in(&text)
                .unwrap()
                .map_or_else(|| "none".into(), |t| js(&t));
            Outcome::Ok(with(vec![
                ("plain", js(&plain)),
                ("prose", js(&prose)),
                ("gdd", Value::Bool(speaks_of_the_gdd(&prose).unwrap())),
                ("request", request.into()),
                ("inline", inline),
            ]))
        }
        "caption" => {
            let text = JsString::from_units(units(input, "text"));
            let form = caption_form(&text, &text_of(input, "name").into()).unwrap();
            Outcome::ok(form.as_str())
        }
        "names" => {
            let path = units(input, "path");
            Outcome::Ok(with(vec![
                ("says", Value::Bool(name_says_design(&path).unwrap())),
                ("never", Value::Bool(is_never_the_design(&path).unwrap())),
                ("support", Value::Bool(is_support_document(&path).unwrap())),
                ("words", strings(&document_words(&path).unwrap())),
            ]))
        }
        "also" => {
            let others: Vec<JsString> = input
                .get("others")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|o| o.as_str().unwrap().clone())
                .collect();
            Outcome::Ok(Value::String(also_offered(&text_of(input, "how"), &others)))
        }
        "away" => {
            let text = units(input, "text");
            let number = |key: &str| sb_replay::to_number(input.get(key).unwrap()) as usize;
            let the_gdd = input.get("theGdd") == Some(&Value::Bool(true));
            let away = turned_away(&text, number("at"), number("end"), the_gdd).unwrap();
            Outcome::Ok(Value::Bool(away))
        }
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn the_recorded_messages_read_as_the_original_reads_them() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM1/intake.json");
    let report = assert_replay(&path, run);
    assert!(report.total >= 500);
}

/// What the original's own intake and attached-design tests asked and were answered, each case
/// under its test's name (`capture.setup.ts`).
#[test]
fn the_original_intake_tests() {
    for file in [
        "tests-intake.json",
        "tests-intake-request.json",
        "tests-attached-design.json",
        "tests-attached-design-many.json",
        "tests-bot.attachments.json",
        "tests-app.attachments.json",
        "tests-channel.attachments.json",
    ] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-campaign/W9-CAM1")
            .join(file);
        assert_replay(&path, run);
    }
}
