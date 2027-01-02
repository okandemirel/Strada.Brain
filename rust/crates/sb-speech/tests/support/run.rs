//! What the ported tests share: a logger, and the parts over a script.

use std::rc::Rc;
use std::sync::Once;

use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::json;
use sb_log::create_logger;
use sb_replay::TempDir;
use sb_speech::core::incoming_audio_transcription::{
    AudioServices, IncomingAudioTranscriptionResult, transcribe_incoming_audio_message,
};
use sb_speech::core::local_stt_engine::LocalSttEngine;

use super::{FakeHost, Modules, Script, net};

pub fn logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = TempDir::new().unwrap();
        create_logger("error", &format!("{}/log.txt", dir.path())).unwrap();
    });
}

/// A script from JSON text.
pub fn script(spec: &str) -> Rc<Script> {
    logger();
    Script::new(json::parse(spec).unwrap())
}

pub fn engine(script: &Rc<Script>, vars: &[(&str, &str)]) -> LocalSttEngine {
    let env = vars
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    LocalSttEngine::new(
        Rc::new(FakeHost {
            env,
            script: script.clone(),
        }),
        Rc::new(Modules(script.clone())),
    )
}

pub fn voice(name: &str, mime_type: &str) -> Attachment {
    Attachment {
        r#type: AttachmentType::Audio,
        name: name.to_owned().into(),
        url: None,
        data: Some(b"voice-data".to_vec()),
        mime_type: Some(mime_type.to_owned()),
        size: Some(10.0),
    }
}

pub fn message(text: &str, attachments: Vec<Attachment>) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Web,
        chat_id: "chat-1".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "user-1".to_owned(),
        text: text.into(),
        attachments: Some(attachments),
        reply_to: None,
        reply_token: None,
        timestamp: 0.0,
    }
}

/// `transcribeIncomingAudioMessage(msg, "/tmp/project")` in a world of its own.
pub fn transcribe(
    script: &Rc<Script>,
    vars: &[(&str, &str)],
    message: IncomingMessage,
) -> IncomingAudioTranscriptionResult {
    let services = AudioServices {
        engine: engine(script, vars),
        net: net(script),
    };
    sb_rt::run(async move {
        transcribe_incoming_audio_message(services, message, "/tmp/project".to_owned()).await
    })
    .unwrap()
    .unwrap()
}

/// The URLs `fetch` was called with.
pub fn fetched(script: &Script) -> Vec<String> {
    calls(script, "fetch")
}

/// The second item of every event of a kind.
pub fn calls(script: &Script, kind: &str) -> Vec<String> {
    script
        .events
        .borrow()
        .iter()
        .filter(|(_, e)| super::items(e).first().and_then(super::text).as_deref() == Some(kind))
        .map(|(_, e)| {
            super::items(e)
                .get(1)
                .and_then(super::text)
                .unwrap_or_default()
        })
        .collect()
}

/// An obviously invented key, in two pieces.
pub fn key(prefix: &str) -> String {
    format!("{prefix}-test")
}
