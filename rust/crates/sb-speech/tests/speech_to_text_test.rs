//! `agents/tools/speech-to-text.test.ts`.
#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::Object;
use sb_speech::agents::tools::speech_to_text::SpeechToTextTool;
use support::run::{calls, fetched, key, script};
use support::{Script, net};

fn download(script: &Rc<Script>, url: &str) -> ToolExecutionResult {
    transcribe(script, url, "/tmp/project")
}

fn transcribe(script: &Rc<Script>, url: &str, project: &str) -> ToolExecutionResult {
    let tool = SpeechToTextTool::new(net(script), key("sk"));
    let mut input = Object::new();
    input.insert("audio_url", url);
    let context = ToolContext {
        project_path: project.to_owned(),
        ..ToolContext::default()
    };
    sb_rt::run(async move { tool.execute(input, context).await })
        .unwrap()
        .unwrap()
}

#[test]
fn downloads_a_remote_clip_through_the_address_pinned_transport_with_redirects_refused() {
    let clip = script(
        r#"{"policy":[{"status":200,"zeros":1000}],"fetch":[{"body":"{\"text\":\"hello\"}"}]}"#,
    );
    let result = download(&clip, "https://cdn.example.com/voice.ogg");
    assert_ne!(result.is_error, Some(true), "{:?}", result.content);
    assert_eq!(
        calls(&clip, "policy"),
        ["https://cdn.example.com/voice.ogg"]
    );
    assert_eq!(calls(&clip, "dispose").len(), 1);
    // The only plain fetch left is the call to the transcription API itself.
    assert_eq!(fetched(&clip).len(), 1);
    assert!(fetched(&clip)[0].contains("/audio/transcriptions"));

    let moved = script(
        r#"{"policy":[{"status":302,"headers":{"location":"https://x.example.com/v.ogg"}}]}"#,
    );
    let result = download(&moved, "https://cdn.example.com/voice.ogg");
    assert_eq!(
        result.content.to_string_lossy(),
        "Transcription failed: Too many redirects (more than 0)."
    );
    assert_eq!(calls(&moved, "policy").len(), 1);
    assert!(fetched(&moved).is_empty());
}

#[test]
fn refuses_a_body_past_the_size_cap_even_when_content_length_is_absent() {
    let huge = script(r#"{"policy":[{"status":200,"zeros":31457280}]}"#);
    let result = download(&huge, "https://cdn.example.com/huge.ogg");
    assert_eq!(result.is_error, Some(true));
    assert!(result.content.to_string_lossy().contains("exceeds 25MB"));
    assert_eq!(calls(&huge, "dispose").len(), 1);
    assert!(fetched(&huge).is_empty());
}

/// `d.` is a folder of its own to Node; the system alone looks into `d`.
#[cfg(windows)]
#[test]
fn a_local_clip_is_found_under_the_name_node_gives_it() {
    let dir = sb_replay::TempDir::new().unwrap();
    let project = dir.path();
    let folder = format!("{project}\\d.");
    std::fs::create_dir(sb_js::path::named(&folder)).unwrap();
    std::fs::write(sb_js::path::named(&format!("{folder}\\v.ogg")), "clip").unwrap();
    let told = script(r#"{"fetch":[{"body":"{\"text\":\"hello\"}"}]}"#);
    let result = transcribe(&told, "d./v.ogg", &project);
    assert_ne!(result.is_error, Some(true), "{:?}", result.content);
    assert_eq!(fetched(&told).len(), 1);
}
