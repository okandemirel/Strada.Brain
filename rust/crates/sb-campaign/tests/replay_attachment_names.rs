//! W12-CAMP1 (F238.3): attachment names with lone surrogates through the campaign intake, as
//! recorded from the original by `record-names.ts`.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_campaign::campaign::campaign_intake::{
    CampaignIntent, also_offered, detect_campaign_intent,
};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, object};

fn units(value: &Value, key: &str) -> JsString {
    value.get(key).and_then(Value::as_str).unwrap().clone()
}

fn with(mut fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.drain(..).collect::<Object>())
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

fn run(case: &Case) -> Option<Outcome> {
    let input = &case.input;
    match case.op.as_str() {
        "intent" => {
            let attachments = input
                .get("files")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|file| Attachment {
                    r#type: AttachmentType::Document,
                    name: units(file, "name"),
                    url: None,
                    data: Some(units(file, "body").to_string_lossy().into_bytes()),
                    mime_type: None,
                    size: None,
                })
                .collect();
            let message = IncomingMessage {
                channel_type: ChannelType::Cli,
                chat_id: "c".into(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "u".into(),
                text: units(input, "caption"),
                attachments: Some(attachments),
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            };
            Some(match detect_campaign_intent(&message) {
                Ok(found) => Outcome::Ok(intent(found)),
                Err(err) => Outcome::error("Error", err.to_string()),
            })
        }
        "alsoOffered" => {
            let others: Vec<JsString> = input
                .get("others")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|o| o.as_str().unwrap().clone())
                .collect();
            Some(Outcome::Ok(Value::String(also_offered(
                "attached", &others,
            ))))
        }
        // The task row's two cases are replayed in sb-records.
        _ => None,
    }
}

#[test]
fn names_with_lone_surrogates_are_read_as_the_original_reads_them() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/names.json");
    let mut replayed = 0;
    for case in sb_replay::load(&fixture).unwrap() {
        if let Some(found) = run(&case) {
            assert_eq!(found, case.expect, "{}", case.name);
            replayed += 1;
        }
    }
    assert_eq!(replayed, 26);
}
