//! `core/incoming-audio-transcription.test.ts`.
#![allow(clippy::unwrap_used)]

mod support;

use support::run::{fetched, key, message, script, transcribe, voice};

fn answers(text: &str) -> String {
    format!(r#"{{"fetch":[{{"body":"{{\"text\":\"{text}\"}}"}}]}}"#)
}

#[test]
fn returns_the_original_message_when_no_audio_attachment_exists() {
    let script = script("{}");
    let mut msg = message("hello", Vec::new());
    msg.attachments = None;
    let result = transcribe(&script, &[], msg.clone());
    assert!(!result.should_drop);
    assert_eq!(result.message, msg);
}

#[test]
fn replaces_a_voice_placeholder_with_the_transcribed_text() {
    let script = script(&answers("merhaba dunya"));
    let msg = message("(voice message)", vec![voice("voice.wav", "audio/wav")]);
    let result = transcribe(&script, &[("OPENAI_API_KEY", &key("sk"))], msg);
    assert!(!result.should_drop);
    assert_eq!(result.message.text.to_string_lossy(), "merhaba dunya");
}

#[test]
fn normalizes_codec_qualified_webm_audio_before_transcription_validation() {
    let script = script(&answers("normalized transcript"));
    let attachment = voice("voice.webm", "audio/webm;codecs=opus");
    let msg = message("(voice message)", vec![attachment]);
    let result = transcribe(&script, &[("OPENAI_API_KEY", &key("sk"))], msg);
    assert!(!result.should_drop);
    assert_eq!(
        result.message.text.to_string_lossy(),
        "normalized transcript"
    );
}

#[test]
fn drops_pure_audio_messages_when_transcription_is_unavailable() {
    let script = script("{}");
    let msg = message("", vec![voice("voice.ogg", "audio/ogg")]);
    let result = transcribe(&script, &[], msg);
    assert!(result.should_drop);
    assert!(result.user_warning.unwrap().contains("transcription"));
}

#[test]
fn recognises_turkish_voice_placeholder_and_replaces_it_with_transcript() {
    let script = script(&answers("merhaba dünya"));
    let msg = message("(sesli mesaj)", vec![voice("voice.ogg", "audio/ogg")]);
    let result = transcribe(&script, &[("OPENAI_API_KEY", &key("sk"))], msg);
    assert!(!result.should_drop);
    assert_eq!(result.message.text.to_string_lossy(), "merhaba dünya");
}

#[test]
fn uses_groq_whisper_when_openai_is_unavailable() {
    let script = script(&answers("hello from groq"));
    let msg = message("(voice message)", vec![voice("voice.ogg", "audio/ogg")]);
    let result = transcribe(&script, &[("GROQ_API_KEY", &key("gsk"))], msg);
    assert!(!result.should_drop);
    assert_eq!(result.message.text.to_string_lossy(), "hello from groq");
    assert!(fetched(&script)[0].contains("groq.com"));
}

#[test]
fn respects_explicit_stt_provider_groq_even_when_openai_key_is_available() {
    let script = script(&answers("groq transcript"));
    let msg = message("", vec![voice("voice.ogg", "audio/ogg")]);
    let vars = [
        ("OPENAI_API_KEY", key("sk")),
        ("GROQ_API_KEY", key("gsk")),
        ("STT_PROVIDER", "groq".to_owned()),
    ];
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let result = transcribe(&script, &vars, msg);
    assert!(!result.should_drop);
    assert_eq!(result.message.text.to_string_lossy(), "groq transcript");
    assert!(fetched(&script)[0].contains("groq.com"));
}

#[test]
fn recognises_all_i18n_voice_placeholders_as_non_meaningful_text() {
    for placeholder in [
        "(voice message)",
        "(sesli mesaj)",
        "(mensaje de voz)",
        "(Sprachnachricht)",
        "(음성 메시지)",
        "(message vocal)",
        "（语音消息）",
        "(音声メッセージ)",
    ] {
        let script = script("{}");
        let msg = message(placeholder, vec![voice("voice.ogg", "audio/ogg")]);
        let result = transcribe(&script, &[], msg);
        assert!(result.should_drop, "{placeholder}");
    }
}
