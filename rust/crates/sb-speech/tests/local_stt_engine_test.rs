//! `core/local-stt-engine.test.ts`. The case that only calls `disposeLocalStt` is left out with
//! the function; the `isLocalSttAvailable` cases ask `transcribe_local` the same.
#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_speech::core::local_stt_engine::ffmpeg_input_args;
use support::Script;
use support::run::{calls, engine, key, message, script, transcribe, voice};

fn once(script: &Rc<Script>, vars: &[(&str, &str)], mime: &str) -> Option<String> {
    let engine = engine(script, vars);
    let mime = mime.to_owned();
    let text = sb_rt::run(async move { engine.transcribe_local(b"audio", &mime).await })
        .unwrap()
        .unwrap();
    text.map(|t| t.to_string_lossy())
}

/// A mode in which nothing is even imported.
fn off(mode: &str) {
    let script = script("{}");
    assert_eq!(once(&script, &[("STT_MODE", mode)], "audio/webm"), None);
    assert!(script.events.borrow().is_empty());
}

#[test]
fn returns_null_when_stt_mode_is_disabled() {
    off("disabled");
}

#[test]
fn returns_null_when_stt_mode_is_cloud() {
    off("cloud");
}

#[test]
fn returns_null_when_huggingface_transformers_is_not_installed() {
    let script = script("{}");
    assert_eq!(once(&script, &[], "audio/webm"), None);
    assert_eq!(calls(&script, "import"), ["transformers"]);
}

#[test]
fn returns_false_when_stt_mode_is_disabled() {
    off(" Disabled ");
}

#[test]
fn returns_false_when_stt_mode_is_cloud() {
    off("CLOUD");
}

#[test]
fn returns_false_when_huggingface_transformers_is_not_available() {
    let script = script("{}");
    let engine = engine(&script, &[]);
    sb_rt::run(async move {
        for _ in 0..2 {
            assert_eq!(
                engine
                    .transcribe_local(b"audio", "audio/ogg")
                    .await
                    .unwrap(),
                None
            );
        }
    })
    .unwrap();
    // Asked for once, and remembered.
    assert_eq!(calls(&script, "import"), ["transformers"]);
}

/// Packages whose pipeline loads as `loads` says, and a `wavefile` that decodes anything.
fn whisper(loads: &str, heard: &str) -> Rc<Script> {
    script(&format!(
        r#"{{"transformers":{{"loads":{loads},"runs":[{{"ok":{{"text":"{heard}"}}}}]}},
            "wavefile":{{"kind":"f32","samples":[0.1,0.2,0.3]}}}}"#
    ))
}

#[test]
fn retries_the_model_load_after_a_transient_failure_instead_of_caching_it() {
    let script = whisper(r#"[{"reject":"network blip"},{"ok":1}]"#, "hello world");
    let engine = engine(&script, &[]);
    sb_rt::run(async move {
        let first = engine.transcribe_local(b"RIFF", "audio/wav").await.unwrap();
        assert_eq!(first, None);
        let second = engine.transcribe_local(b"RIFF", "audio/wav").await.unwrap();
        assert_eq!(second.unwrap().to_string_lossy(), "hello world");
    })
    .unwrap();
    assert_eq!(calls(&script, "pipeline").len(), 2);
}

#[test]
fn leaves_no_30_s_timeout_timer_behind_after_a_transcription() {
    let script = whisper(r#"[{"ok":1}]"#, "done");
    let engine = engine(&script, &[]);
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let started = sb_rt::date_now();
        let text = engine.transcribe_local(b"RIFF", "audio/wav").await.unwrap();
        assert_eq!(text.unwrap().to_string_lossy(), "done");
        // A timer still pending would carry the clock to its end.
        sb_rt::idle().await;
        assert!(sb_rt::date_now() - started < 30_000.0);
    })
    .unwrap();
}

#[test]
fn pins_the_demuxer_to_the_validated_mime_type_and_allows_file_access_only() {
    let args = |mime, path| ffmpeg_input_args(mime, path).unwrap();
    assert_eq!(
        args("audio/ogg; codecs=opus", "/tmp/x/input.ogg"),
        [
            "-protocol_whitelist",
            "file",
            "-f",
            "ogg",
            "-i",
            "/tmp/x/input.ogg"
        ]
    );
    assert_eq!(
        args("audio/mpeg", "in.mp3"),
        ["-protocol_whitelist", "file", "-f", "mp3", "-i", "in.mp3"]
    );
    assert_eq!(
        args("audio/webm", "in.webm")[..4],
        ["-protocol_whitelist", "file", "-f", "webm"]
    );
    assert_eq!(args("audio/mp4", "in.m4a")[2..4], ["-f", "mp4"]);
}

#[test]
fn refuses_a_type_it_has_no_demuxer_for_rather_than_letting_ffmpeg_guess() {
    assert_eq!(ffmpeg_input_args("audio/x-unknown", "in.audio"), None);
}

// incoming-audio-transcription with local STT

#[test]
fn updated_error_message_mentions_local_and_cloud_options() {
    let script = script("{}");
    let msg = message("", vec![voice("voice.ogg", "audio/ogg")]);
    let result = transcribe(&script, &[], msg);
    assert!(result.should_drop);
    let warning = result.user_warning.unwrap();
    assert!(warning.contains("@huggingface/transformers"));
    assert!(warning.contains("OPENAI_API_KEY"));
}

#[test]
fn drops_audio_when_stt_mode_is_disabled() {
    let script = script("{}");
    let msg = message("", vec![voice("voice.ogg", "audio/ogg")]);
    let result = transcribe(&script, &[("STT_MODE", "disabled")], msg);
    assert!(result.should_drop);
    assert!(result.user_warning.unwrap().contains("disabled"));
}

#[test]
fn uses_cloud_when_stt_mode_is_cloud() {
    let script = script(r#"{"fetch":[{"body":"{\"text\":\"cloud transcript\"}"}]}"#);
    let msg = message("(voice message)", vec![voice("voice.ogg", "audio/ogg")]);
    let key = key("sk");
    let vars = [("STT_MODE", "cloud"), ("OPENAI_API_KEY", key.as_str())];
    let result = transcribe(&script, &vars, msg);
    assert!(!result.should_drop);
    assert_eq!(result.message.text.to_string_lossy(), "cloud transcript");
    assert_eq!(calls(&script, "import"), Vec::<String>::new());
}

#[test]
fn preserves_text_alongside_untranscribable_audio() {
    let script = script("{}");
    let msg = message(
        "Here is a voice note",
        vec![voice("voice.ogg", "audio/ogg")],
    );
    let result = transcribe(&script, &[], msg);
    assert!(!result.should_drop);
    assert_eq!(
        result.message.text.to_string_lossy(),
        "Here is a voice note"
    );
}
