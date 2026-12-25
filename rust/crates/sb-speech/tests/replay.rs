//! The cases recorded from the original (`rust/fixtures/sb-speech/W7-SPCH/record.ts`), replayed:
//! results, error text and the order of collaborator calls, log lines among them.
#![cfg(unix)]
// Byte offsets into recorded JSON, at ASCII marks.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::string_slice,
    clippy::disallowed_methods
)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{LogEntry, Logger, create_logger};
use sb_replay::{Case, Outcome, TempDir, object};
use sb_speech::agents::tools::speech_to_text::SpeechToTextTool;
use sb_speech::core::incoming_audio_transcription::{
    AudioServices, transcribe_incoming_audio_message,
};
use sb_speech::core::local_stt_engine::{LocalSttEngine, ffmpeg_input_args};
use support::{
    FakeHost, Modules, Script, base64_encode, bytes, field, items, net, s, stringify_value, text,
};

struct World {
    logger: &'static Logger,
    marks: std::cell::Cell<u32>,
    /// Holds `proj`, `fake-bin` and the temporary folder, as the recording's home does.
    home: String,
}

fn write(path: &str, data: &[u8]) {
    fs::write(path, data).unwrap();
}

fn set_up(home: &str) {
    for dir in ["proj/sub", "proj/folder.ogg", "fake-bin"] {
        fs::create_dir_all(format!("{home}/{dir}")).unwrap();
    }
    let fake = format!("{home}/fake-bin");
    let program = |name: &str, body: String| {
        let path = format!("{fake}/{name}");
        write(&path, format!("#!/bin/sh\n{body}").as_bytes());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    program(
        "which",
        format!("cat \"{fake}/which.out\"\nexit $(cat \"{fake}/which.code\")\n"),
    );
    program(
        "ffmpeg",
        format!(
            "for a; do echo \"$a\" >> \"{fake}/ffmpeg.args\"; if [ \"$p\" = \"-i\" ]; then cp \
             \"$a\" \"{fake}/ffmpeg.in\"; fi; p=$a; done\ncase $(cat \"{fake}/ffmpeg.mode\") in\n  \
             fail) echo boom >&2; exit 1;;\n  silent) exit 0;;\nesac\ncp \"{fake}/ffmpeg.out\" \
             \"$p\"\n"
        ),
    );
    for (file, content) in [
        ("a.ogg", "ogg-bytes"),
        ("sub/b.MP3", "mp3-bytes"),
        ("c.txt", "text"),
        ("noext", "x"),
        ("empty.wav", ""),
    ] {
        write(&format!("{home}/proj/{file}"), content.as_bytes());
    }
    let huge = fs::File::create(format!("{home}/proj/huge.flac")).unwrap();
    huge.set_len(25 * 1024 * 1024 + 1).unwrap();
    write(&format!("{home}/outside.ogg"), b"outside");
}

impl World {
    fn mark(&self) -> String {
        self.marks.set(self.marks.get() + 1);
        let line = format!("--- case {}", self.marks.get());
        self.logger.error(line.clone(), None).unwrap();
        line
    }

    fn env(&self, vars: &Value) -> Vec<(String, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut env = vec![
            ("HOME".to_owned(), self.home.clone()),
            ("STRADA_HOME".to_owned(), format!("{}/.strada", self.home)),
            ("TMPDIR".to_owned(), self.home.clone()),
            ("PATH".to_owned(), format!("{}/fake-bin:{path}", self.home)),
        ];
        if let Some(vars) = vars.as_object() {
            for (key, value) in vars.iter() {
                let key = key.to_string_lossy();
                env.retain(|(k, _)| *k != key);
                env.push((key, text(value).unwrap_or_default()));
            }
        }
        env
    }

    fn mask(&self, value: &Value) -> Value {
        let cwd = std::env::current_dir().unwrap();
        // Where this process runs stands for where the recording ran.
        let cwd = cwd.to_string_lossy().into_owned();
        let home = &self.home;
        let mut shown = stringify_value(value);
        // The temporary folder of a conversion first: it is innermost.
        while let Some(at) = shown.find("/strada-stt-") {
            let from = shown[..at].rfind(['"', '\\', ' ']).map_or(0, |i| i + 1);
            // A JSON escape's own letter stays before the path.
            let from = from + shown[from..at].find('/').unwrap_or(0);
            let end = at + "/strada-stt-".len() + 6;
            shown.replace_range(from..end, "<stt>");
        }
        let shown = shown
            .replace(home.as_str(), "<home>")
            .replace(&home.to_lowercase(), "<home-lower>")
            .replace(&cwd, "<cwd>");
        sb_js::json::parse(&shown).unwrap()
    }

    fn run(&self, case: &Case) -> Outcome {
        let input = case.input.clone();
        match case.op.as_str() {
            "sttMode" => {
                let vars = match field(&input, "mode") {
                    Value::Null => Value::Undefined,
                    mode => object([("STT_MODE", mode)]),
                };
                let engine = self.engine(&Script::new(Value::Null), self.env(&vars));
                Outcome::ok(s(&engine.stt_mode()))
            }
            "ffmpegInputArgs" => {
                let mime = text(&field(&input, "mime")).unwrap();
                let path = text(&field(&input, "path")).unwrap();
                Outcome::Ok(ffmpeg_input_args(&mime, &path).map_or_else(
                    || object([("$js", s("undefined"))]),
                    |args| Value::Array(args.iter().map(|a| s(a)).collect()),
                ))
            }
            _ => Outcome::Ok(self.run_world(&case.op, input)),
        }
    }

    fn engine(&self, script: &Rc<Script>, env: Vec<(String, String)>) -> LocalSttEngine {
        LocalSttEngine::new(Rc::new(FakeHost { env }), Rc::new(Modules(script.clone())))
    }

    fn run_world(&self, op: &str, mut input: Value) -> Value {
        let fake = format!("{}/fake-bin", self.home);
        let which = field(&input, "which");
        let out = match (&which, which.get("out").and_then(text)) {
            (_, Some(out)) => out.replace("<fake>", &fake),
            (Value::Bool(false), _) => String::new(),
            _ => format!("{fake}/ffmpeg\n"),
        };
        let code = which.get("code").map_or_else(
            || f64::from(u8::from(which == Value::Bool(false))),
            sb_replay::to_number,
        );
        write(&format!("{fake}/which.out"), out.as_bytes());
        write(&format!("{fake}/which.code"), code.to_string().as_bytes());
        let ffmpeg = field(&input, "ffmpeg");
        let mode = ffmpeg.get("mode").and_then(text);
        write(
            &format!("{fake}/ffmpeg.mode"),
            mode.as_deref().unwrap_or("copy").as_bytes(),
        );
        write(
            &format!("{fake}/ffmpeg.out"),
            &bytes(&field(&ffmpeg, "out")),
        );
        let _ = fs::remove_file(format!("{fake}/ffmpeg.args"));
        let _ = fs::remove_file(format!("{fake}/ffmpeg.in"));

        // A project folder written as `<home>/...`.
        let project = input
            .get("projectPath")
            .and_then(text)
            .map(|p| p.replace("<home>", &self.home))
            .unwrap_or_else(|| format!("{}/proj", self.home));
        let env = self.env(&field(&input, "vars"));
        if let Value::Object(object) = &mut input {
            object.insert("vars", Value::Undefined);
        }
        let vars = env;
        let script = Script::new(input.clone());
        *script.mark.borrow_mut() = self.mark();
        let hangs = stringify_value(&input).contains("\"hang\"");

        let (engine, script_in, op) = (self.engine(&script, vars), script.clone(), op.to_owned());
        let outcome = sb_rt::run(async move {
            if hangs {
                sb_rt::use_virtual_time();
            }
            call(&op, engine, script_in, project).await
        })
        .unwrap();

        // Log lines are interleaved with the other calls where they were written.
        let events = merged(&script);
        let read = |name: &str| fs::read(format!("{fake}/{name}")).ok();
        let left = fs::read_dir(&self.home)
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("strada-stt-")
            })
            .count();
        self.mask(&object([
            ("outcome", outcome),
            ("events", events),
            (
                "ffmpegArgs",
                read("ffmpeg.args").map_or(Value::Null, |a| s(&String::from_utf8_lossy(&a))),
            ),
            (
                "ffmpegIn",
                read("ffmpeg.in").map_or(Value::Null, |a| s(&base64_encode(&a))),
            ),
            ("left", Value::Number(left as f64)),
        ]))
    }
}

/// The script's events with the log lines between them.
fn merged(script: &Script) -> Value {
    let lines = script.logged();
    let line = |e: &LogEntry| {
        let meta = e.meta.as_ref().map_or(Value::Null, |meta| {
            let mut kept = Object::new();
            for (key, value) in meta.iter() {
                if *value != Value::Undefined {
                    kept.insert(key.clone(), value.clone());
                }
            }
            Value::Object(kept)
        });
        Value::Array(vec![
            s("log"),
            s(e.level.name()),
            Value::String(e.message.clone()),
            meta,
        ])
    };
    let mut out = Vec::new();
    let mut written = 0;
    for (before, event) in script.events.borrow().iter() {
        out.extend(lines[written..*before].iter().map(line));
        written = *before;
        out.push(event.clone());
    }
    out.extend(lines[written..].iter().map(line));
    Value::Array(out)
}

async fn call(op: &str, engine: LocalSttEngine, script: Rc<Script>, project: String) -> Value {
    let ok = |value: Value| object([("ok", value)]);
    let threw = |message: JsString| object([("threw", Value::String(message))]);
    match op {
        "local" => {
            let mut results = Vec::new();
            for step in items(&script.spec("calls")) {
                let audio = bytes(&field(&step, "audio"));
                let mime = text(&field(&step, "mime")).unwrap();
                let shown = |r: Option<JsString>| r.map_or(Value::Null, Value::String);
                if field(&step, "twice") == Value::Bool(true) {
                    let both = (0..2)
                        .map(|_| {
                            let (engine, audio, mime) =
                                (engine.clone(), audio.clone(), mime.clone());
                            sb_rt::start(
                                async move { engine.transcribe_local(&audio, &mime).await },
                            )
                        })
                        .collect();
                    match sb_rt::try_all(both).await {
                        Ok(r) => results.push(Value::Array(r.into_iter().map(shown).collect())),
                        Err(e) => return threw(e.message_js()),
                    }
                } else {
                    match engine.transcribe_local(&audio, &mime).await {
                        Ok(r) => results.push(shown(r)),
                        Err(e) => return threw(e.message_js()),
                    }
                }
            }
            ok(Value::Array(results))
        }
        "incoming" => {
            let attachments = script.spec("attachments").as_array().map(|list| {
                list.iter()
                    .map(|a| Attachment {
                        r#type: match text(&field(a, "type")).as_deref() {
                            Some("audio") => AttachmentType::Audio,
                            Some("image") => AttachmentType::Image,
                            _ => AttachmentType::File,
                        },
                        name: text(&field(a, "name")).unwrap_or_default(),
                        url: text(&field(a, "url")),
                        data: a
                            .get("data")
                            .and_then(text)
                            .map(|_| bytes(&field(a, "data"))),
                        mime_type: text(&field(a, "mimeType")),
                        size: a.get("size").map(sb_replay::to_number),
                    })
                    .collect()
            });
            let message = IncomingMessage {
                channel_type: ChannelType::Web,
                chat_id: "chat-1".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "user-1".to_owned(),
                text: script.spec("text").as_str().cloned().unwrap_or_default(),
                attachments,
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            };
            let services = AudioServices {
                engine,
                net: net(&script),
            };
            match transcribe_incoming_audio_message(services, message, project).await {
                Ok(result) => ok(object([
                    ("text", Value::String(result.message.text)),
                    ("shouldDrop", Value::Bool(result.should_drop)),
                    (
                        "userWarning",
                        result.user_warning.map_or(Value::Null, |w| s(&w)),
                    ),
                ])),
                Err(e) => threw(e.message_js()),
            }
        }
        "tool" => {
            let args: Vec<String> = items(&script.spec("args"))
                .iter()
                .filter_map(text)
                .collect();
            let tool = match args.as_slice() {
                [key] => SpeechToTextTool::new(net(&script), key.as_str()),
                [key, base, model] => SpeechToTextTool::with_endpoint(
                    net(&script),
                    key.as_str(),
                    base.as_str(),
                    model.as_str(),
                ),
                _ => unreachable!("the constructor's arguments"),
            };
            let given = script.spec("input");
            let input = given.as_object().cloned().unwrap_or_default();
            let context = ToolContext {
                project_path: project,
                ..ToolContext::default()
            };
            match tool.execute_value(&input, &context).await {
                Ok((content, is_error)) => {
                    let mut out = Object::new();
                    let content = match content {
                        Value::Undefined => object([("$js", s("undefined"))]),
                        other => other,
                    };
                    out.insert("content", content);
                    if let Some(is_error) = is_error {
                        out.insert("isError", Value::Bool(is_error));
                    }
                    ok(Value::Object(out))
                }
                Err(e) => threw(e.message_js()),
            }
        }
        other => panic!("unknown op {other}"),
    }
}

fn replay(file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-speech/W7-SPCH")
        .join(file);
    let dir = TempDir::new().unwrap();
    // A capital, so that the lower-cased path differs, as the recording's does.
    let home = format!("{}/Home", dir.path());
    set_up(&home);
    let world = World {
        logger: create_logger("debug", &format!("{}/log.txt", dir.path())).unwrap(),
        marks: std::cell::Cell::new(0),
        home,
    };
    sb_replay::assert_replay(&path, |case| world.run(case));
}

#[test]
fn replays_the_recorded_cases() {
    replay("cases.json");
    if Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-speech/W7-SPCH/heldout.json")
        .exists()
    {
        replay("heldout.json");
    }
}
