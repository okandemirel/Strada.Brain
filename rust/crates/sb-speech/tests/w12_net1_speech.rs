//! `speech-to-text` over the real `fetch` and over a file that cannot be read, against
//! `fixtures/sb-net/W12-NET1/speech.ts`.

// The recording names the paths as Unix does, and mode bits are its.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::{self, Object, Value};
use sb_net::net::{Client, SocketTransport, TlsTrust};
use sb_net::utils::media_processor::MediaNet;
use sb_rt::{detach, start};
use sb_speech::agents::tools::speech_to_text::{SpeechNet, SpeechToTextTool};
use sb_speech::core::incoming_audio_transcription::{
    AudioServices, transcribe_incoming_audio_message,
};
use sb_speech::core::local_stt_engine::LocalSttEngine;
use support::{FakeHost, Modules, Script, message_of};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

mod support;

type Events = Rc<RefCell<Vec<String>>>;

fn speech_net() -> SpeechNet {
    SpeechNet {
        fetch: Rc::new(Client::global()),
        media: MediaNet {
            transport: Rc::new(SocketTransport::new(TlsTrust::default())),
            resolver: None,
        },
    }
}

/// A request whole: which of the two files it carries, and the connection to answer it on.
async fn take(listener: &TcpListener) -> (&'static str, TcpStream) {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut read = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let count = stream.read(&mut chunk).await.unwrap();
        read.extend_from_slice(&chunk[..count]);
        let text = String::from_utf8_lossy(&read).into_owned();
        // The form ends with its closing boundary.
        if count == 0 || text.trim_end().ends_with("--") {
            let name = if text.contains("invented too") {
                "b"
            } else {
                "a"
            };
            return (name, stream);
        }
    }
}

async fn answer(name: &str, mut stream: TcpStream, events: &Events) {
    events.borrow_mut().push(format!("answer {name}"));
    let body = format!(r#"{{"text":"heard {name}"}}"#);
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        sb_js::len16(&body)
    );
    stream
        .write_all(format!("{head}{body}").as_bytes())
        .await
        .unwrap();
    // Held open: the client's pool may send on it again.
    sb_rt::sleep(500.0).await;
}

/// The recorder's events, its log lines left to the comparison of what is settled.
fn recorded(events: &Value) -> Vec<String> {
    let word = |v: &Value| v.as_str().unwrap().to_string_lossy();
    events
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| {
            let event = event.as_array().unwrap();
            match word(&event[0]).as_str() {
                "log" => None,
                "settled" => Some(format!("settled {} {}", word(&event[1]), word(&event[2]))),
                kind => Some(format!("{kind} {}", word(&event[1]))),
            }
        })
        .collect()
}

async fn over_fetch(project: String, expected: Vec<String>) {
    let events = Events::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = events.clone();
    detach("the server", async move {
        let first = take(&listener).await;
        seen.borrow_mut().push(format!("request {}", first.0));
        let second = take(&listener).await;
        seen.borrow_mut().push(format!("request {}", second.0));
        let later = seen.clone();
        detach("the second answer", async move {
            answer(second.0, second.1, &later).await;
            Ok(())
        });
        while !seen.borrow().iter().any(|e| e.starts_with("settled")) {
            sb_rt::sleep(5.0).await;
        }
        answer(first.0, first.1, &seen).await;
        Ok(())
    });
    let tool = SpeechToTextTool::with_endpoint(
        speech_net(),
        "invented-openai-key",
        base,
        "invented-model",
    );
    let call = |name: &'static str| {
        let (tool, events, project) = (tool.clone(), events.clone(), project.clone());
        start(async move {
            let mut input = Object::new();
            input.insert("audio_url", format!("{name}.ogg").as_str());
            let context = ToolContext {
                project_path: project,
                ..ToolContext::default()
            };
            let (content, _) = tool.execute_value(&input, &context).await.unwrap();
            let content = content.as_str().unwrap().to_string_lossy();
            events
                .borrow_mut()
                .push(format!("settled {name} {content}"));
        })
    };
    let first = call("a");
    while events.borrow().is_empty() {
        sb_rt::sleep(5.0).await;
    }
    let second = call("b");
    first.await;
    second.await;
    assert_eq!(*events.borrow(), expected);
}

#[test]
fn two_calls_over_fetch_happen_in_the_original_s_order() {
    let fixture = sb_replay::fixture_str!("sb-net/W12-NET1/speech.json");
    let fixture = json::parse(fixture).unwrap();
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("log.txt")).unwrap();
    std::fs::write(dir.join("a.ogg"), "OggS invented").unwrap();
    std::fs::write(dir.join("b.ogg"), "OggS invented too").unwrap();
    let expected = recorded(fixture.get("overFetch").unwrap());
    // Calls that wait for one another would wait here for ever.
    let (done, late) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if late.recv_timeout(std::time::Duration::from_secs(60))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            eprintln!("the two calls did not both finish in 60 s");
            std::process::exit(101);
        }
    });
    sb_rt::run(over_fetch(dir.path(), expected)).unwrap();
    drop(done);
}

#[test]
fn a_file_that_cannot_be_read_is_told_as_the_original_tells_it() {
    let fixture = sb_replay::fixture_str!("sb-net/W12-NET1/speech.json");
    let fixture = json::parse(fixture).unwrap();
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("log.txt")).unwrap();
    let project = std::fs::canonicalize(dir.path()).unwrap();
    let project = project.to_str().unwrap().to_owned();
    let locked = format!("{project}/locked.ogg");
    std::fs::write(&locked, "OggS invented").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&locked).is_ok() {
        eprintln!("skipped: this user reads a file of mode 0000 (run as root)");
        return;
    }
    let at = project.clone();
    sb_rt::run(async move {
        let mut input = Object::new();
        input.insert("audio_url", "locked.ogg");
        let context = ToolContext {
            project_path: at.clone(),
            ..ToolContext::default()
        };
        let tool = SpeechToTextTool::new(speech_net(), "invented-openai-key");
        let (content, is_error) = tool.execute_value(&input, &context).await.unwrap();
        let expected = fixture.get("unreadableTool").unwrap();
        let content = content.as_str().unwrap().to_string_lossy();
        assert_eq!(
            content.replace(&at, "{PROJECT}"),
            expected
                .get("content")
                .unwrap()
                .as_str()
                .unwrap()
                .to_string_lossy()
        );
        assert_eq!(is_error, Some(true));

        // The path is a `url`, which a message's audio is fetched from and never read from disk.
        let script = Rc::new(Script::default());
        let message = message_of(
            &json::parse(
                r#"{"text":"","attachments":
                [{"type":"audio","name":"locked.ogg","mimeType":"audio/ogg","url":"locked.ogg"}]}"#,
            )
            .unwrap(),
        );
        let engine = LocalSttEngine::new(
            Rc::new(FakeHost {
                env: vec![(
                    "OPENAI_API_KEY".to_owned(),
                    "invented-openai-key".to_owned(),
                )],
                script: script.clone(),
            }),
            Rc::new(Modules(script)),
        );
        let services = AudioServices {
            engine,
            net: speech_net(),
        };
        let heard = transcribe_incoming_audio_message(services, message, at)
            .await
            .unwrap();
        let expected = fixture.get("unreadableMessage").unwrap();
        assert_eq!(
            Value::Bool(heard.should_drop),
            *expected.get("shouldDrop").unwrap()
        );
        assert_eq!(
            heard.user_warning.as_deref(),
            expected
                .get("userWarning")
                .and_then(Value::as_str)
                .map(|w| w.to_string_lossy())
                .as_deref()
        );
    })
    .unwrap();
}
