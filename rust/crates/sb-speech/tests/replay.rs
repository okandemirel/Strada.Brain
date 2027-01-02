//! The cases recorded from the original (`rust/fixtures/sb-speech/W7-SPCH/record.ts`), replayed:
//! results, error text and the order of collaborator calls, log lines among them.
// Byte offsets into recorded JSON, at ASCII marks.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::string_slice,
    clippy::disallowed_methods
)]

mod support;

use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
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
    FakeHost, Modules, Script, base64_encode, bytes, field, items, message_of, net, s,
    shown_answer, shown_message, shown_text, stringify_value, text,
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
    // `which` (`where` on Windows) and `ffmpeg` are stand-ins of `/bin/sh` scripts, which name
    // their folder with `/`.
    {
        let fake = format!("{home}/fake-bin").replace('\\', "/");
        let dir = format!("{home}/fake-bin");
        let program = |name: &str, body: String| {
            sb_replay::stand_in(Path::new(&dir), name, &body).unwrap();
        };
        let which = format!("cat \"{fake}/which.out\"\nexit $(cat \"{fake}/which.code\")\n");
        if cfg!(windows) {
            program("where", which.clone());
        }
        program("which", which);
        program(
            "ffmpeg",
            format!(
                "for a; do echo \"$a\" >> \"{fake}/ffmpeg.args\"; if [ \"$p\" = \"-i\" ]; then cp \
                 \"$a\" \"{fake}/ffmpeg.in\"; fi; p=$a; done\ncase $(cat \"{fake}/ffmpeg.mode\") in\n  \
                 fail) echo boom >&2; exit 1;;\n  lines) printf 'one\\n\\ntwo  \\n' >&2; exit 3;;\n  \
                 signal) kill -9 $$;;\n  flood) head -c 1200000 /dev/zero | tr '\\0' x >&2; exit 1;;\n  \
                 silent) exit 0;;\nesac\ncp \"{fake}/ffmpeg.out\" \
                 \"$p\"\n"
            ),
        );
    }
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
        // The folder too: each file's run counts from one again, and the log keeps them all.
        let line = format!("--- case {} of {}", self.marks.get(), self.home);
        self.logger.error(line.clone(), None).unwrap();
        line
    }

    fn env(&self, vars: &Value) -> Vec<(String, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut env = vec![
            ("HOME".to_owned(), self.home.clone()),
            ("STRADA_HOME".to_owned(), format!("{}/.strada", self.home)),
            ("TMPDIR".to_owned(), self.home.clone()),
            (
                "PATH".to_owned(),
                format!(
                    "{}/fake-bin{}{path}",
                    self.home,
                    if cfg!(windows) { ';' } else { ':' }
                ),
            ),
        ];
        // What a program needs of Windows to start, and the recording's temporary folder.
        if cfg!(windows) {
            if let Ok(root) = std::env::var("SystemRoot") {
                env.push(("SystemRoot".to_owned(), root));
            }
            env.push(("TEMP".to_owned(), self.home.clone()));
            env.push(("TMP".to_owned(), self.home.clone()));
        }
        if let Some(vars) = vars.as_object() {
            for (key, value) in vars.iter() {
                let key = key.to_string_lossy();
                env.retain(|(k, _)| *k != key);
                let value = text(value).unwrap_or_default();
                env.push((key, value.replace("<home>", &self.home)));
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
        while let Some(at) = shown.find("strada-stt-") {
            // Back to the path's start: `/` or a doubled `\` go on, anything else of JSON stops.
            let bytes = shown.as_bytes();
            let mut from = at;
            while from > 0 && !matches!(bytes[from - 1], b'"' | b' ') {
                if bytes[from - 1] != b'\\' {
                    from -= 1;
                } else if from > 1 && bytes[from - 2] == b'\\' {
                    from -= 2;
                } else {
                    break;
                }
            }
            // A JSON escape's own letter stays before the path.
            let path = &shown[from..at];
            let drive = path.find(':').map(|colon| colon - 1);
            from += drive.or_else(|| path.find('/')).unwrap_or(0);
            let end = at + "strada-stt-".len() + 6;
            shown.replace_range(from..end, "<stt>");
        }
        // As a JSON text spells them: a Windows path has its `\` doubled there.
        let spelled = |path: &str| path.replace('\\', "\\\\");
        let mut shown = shown
            .replace(&spelled(home), "<home>")
            .replace(&spelled(&home.to_lowercase()), "<home-lower>")
            .replace(&spelled(&cwd), "<cwd>");
        if cfg!(windows) {
            shown = with_slashes(&shown);
            // `path.resolve` of the case's invented project folder, as `util.inspect` shows it in
            // a JSON text: the working directory's drive, and each `\` doubled twice.
            let drive: String = cwd.chars().take(2).collect();
            let resolved = format!(r"{drive}\\\\invented\\\\proj\\\\");
            shown = shown.replace(&resolved, "/invented/proj/");
            // A case's own `/c/d` is resolved onto that drive too, and is not recorded here.
            shown = shown.replace(&format!(r"{drive}\\c\\d"), "/c/d");
            shown = shown.replace(&format!("{drive}\\\\x\""), "/x\"");
        }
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
        LocalSttEngine::new(
            Rc::new(FakeHost {
                env,
                script: script.clone(),
            }),
            Rc::new(Modules(script.clone())),
        )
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
        let said = stringify_value(&input);
        let hangs = said.contains("\"hang\"") || said.contains("\"stalls\"");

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
    let line = |tick: Option<Value>, e: &LogEntry| {
        let meta = e.meta.as_ref().map_or(Value::Null, |meta| {
            let mut kept = Object::new();
            for (key, value) in meta.iter() {
                if *value != Value::Undefined {
                    kept.insert(key.clone(), value.clone());
                }
            }
            Value::Object(kept)
        });
        let said = vec![
            s("log"),
            s(e.level.name()),
            Value::String(e.message.clone()),
            meta,
        ];
        Value::Array(tick.into_iter().chain(said).collect())
    };
    let stamps = script.stamps.borrow();
    // The lines of a range, each with its tick where they are counted.
    let shown = |range: std::ops::Range<usize>| -> Vec<Value> {
        range
            .map(|i| line(stamps.get(i).cloned(), &lines[i]))
            .collect()
    };
    let mut out = Vec::new();
    let mut written = 0;
    for (before, event) in script.events.borrow().iter() {
        out.extend(shown(written..*before));
        written = *before;
        out.push(event.clone());
    }
    out.extend(shown(written..lines.len()));
    Value::Array(out)
}

async fn call(op: &str, engine: LocalSttEngine, script: Rc<Script>, project: String) -> Value {
    let ok = |value: Value| object([("ok", value)]);
    let threw = |message: JsString| object([("threw", Value::String(message))]);
    match op {
        "local" => {
            let mut results = Vec::new();
            for step in items(&script.spec("calls")) {
                for (name, value) in field(&step, "vars")
                    .as_object()
                    .iter()
                    .flat_map(|o| o.iter())
                {
                    let set = (name.to_string_lossy(), text(value).unwrap());
                    script.vars.borrow_mut().push(set);
                }
                let audio = bytes(&field(&step, "audio"));
                let mime = text(&field(&step, "mime")).unwrap();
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
                        Ok(r) => {
                            results.push(Value::Array(r.into_iter().map(shown_text).collect()))
                        }
                        Err(e) => return threw(e.message_js()),
                    }
                } else {
                    match engine.transcribe_local(&audio, &mime).await {
                        Ok(r) => results.push(shown_text(r)),
                        Err(e) => return threw(e.message_js()),
                    }
                }
            }
            ok(Value::Array(results))
        }
        "incoming" => {
            let services = AudioServices {
                engine,
                net: net(&script),
            };
            let heard = |spec: &Value| {
                sb_rt::start(transcribe_incoming_audio_message(
                    services.clone(),
                    message_of(spec),
                    project.clone(),
                ))
            };
            let together = script.spec("messages");
            if together != Value::Undefined {
                let all = items(&together).iter().map(heard).collect();
                return match sb_rt::try_all(all).await {
                    Ok(all) => ok(Value::Array(all.into_iter().map(shown_message).collect())),
                    Err(e) => threw(e.message_js()),
                };
            }
            let spec = script.spec.borrow().clone();
            match heard(&spec).await {
                Ok(result) => ok(shown_message(result)),
                Err(e) => threw(e.message_js()),
            }
        }
        "ticks" => {
            count_ticks(engine, script, project).await;
            ok(Value::Null)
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
                Ok(answer) => ok(shown_answer(answer)),
                Err(e) => threw(e.message_js()),
            }
        }
        other => panic!("unknown op {other}"),
    }
}

/// The case's calls made together, with the number of microtasks before each thing they do and
/// before each settles.
async fn count_ticks(engine: LocalSttEngine, script: Rc<Script>, project: String) {
    for step in items(&script.spec("warm")) {
        let mime = text(&field(&step, "mime")).unwrap();
        let audio = bytes(&field(&step, "audio"));
        engine.transcribe_local(&audio, &mime).await.unwrap();
    }
    script.events.borrow_mut().clear();
    // What the warm calls logged is no part of the case.
    let mark = format!("{}, counted", script.mark.borrow());
    let logger = sb_log::get_logger().unwrap();
    logger.error(mark.clone(), None).unwrap();
    *script.mark.borrow_mut() = mark;
    let counted = script.spec("order") != Value::Bool(true);
    let shown = |tick: Value| counted.then_some(tick);
    script.count(shown(Value::Number(0.0)));

    let calls = items(&script.spec("calls"));
    let left = Rc::new(std::cell::Cell::new(calls.len()));
    let mut all = Vec::new();
    for (at, call) in calls.into_iter().enumerate() {
        let (engine, net) = (engine.clone(), net(&script));
        let project = project.clone();
        let made: sb_rt::Task<Value> = if call.get("audio").is_some() {
            sb_rt::start(async move {
                let mime = text(&field(&call, "mime")).unwrap();
                let audio = bytes(&field(&call, "audio"));
                shown_text(engine.transcribe_local(&audio, &mime).await.unwrap())
            })
        } else if let Some(input) = call.get("input").and_then(Value::as_object).cloned() {
            let tool = SpeechToTextTool::new(net, "invented-openai-key");
            let context = ToolContext {
                project_path: project,
                ..ToolContext::default()
            };
            sb_rt::start(async move {
                shown_answer(tool.execute_value(&input, &context).await.unwrap())
            })
        } else {
            let heard = sb_rt::start(transcribe_incoming_audio_message(
                AudioServices { engine, net },
                message_of(&call),
                project,
            ));
            // `.then(shown)`.
            sb_rt::start(async move { shown_message(heard.await.unwrap()) })
        };
        let (script, left) = (script.clone(), left.clone());
        all.push(sb_rt::start(async move {
            let value = made.await;
            script.event(vec![s("settled"), Value::Number(at as f64), value]);
            left.set(left.get() - 1);
        }));
    }
    let mut tick = 0;
    while left.get() > 0 && tick < 200 {
        sb_rt::yield_now().await;
        tick += 1;
        script.count(shown(Value::Number(f64::from(tick))));
    }
    script.count(shown(s("later")));
    for one in all {
        one.await;
    }
    script.count(None);
}

/// The recording writes what is under `<home>` or `<cwd>` with `/`; `path` joins it with this
/// system's separator.
fn with_slashes(json: &str) -> String {
    let mut parts = json.split('<');
    let mut out = parts.next().unwrap_or_default().to_owned();
    // The recorder's pattern runs from a mark to the end of its text, over any mark after it.
    let mut marked = false;
    for part in parts {
        let marks = ["home>", "home-lower>", "cwd>"];
        out.push('<');
        marked |= marks.iter().any(|m| part.starts_with(m));
        let mut pieces = part.splitn(2, '"');
        let path = pieces.next().unwrap_or_default();
        if marked {
            out.push_str(&path.replace("\\\\", "/"));
        } else {
            out.push_str(path);
        }
        if let Some(rest) = pieces.next() {
            out.push('"');
            out.push_str(rest);
            marked = false;
        }
    }
    out
}

fn cut_path(value: &Value) -> bool {
    let shown = stringify_value(value);
    shown.contains("without null bytes") && shown.contains("...\"")
}

fn replay(file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-speech/W7-SPCH")
        .join(file);
    let dir = TempDir::new().unwrap();
    // A capital, so that the lower-cased path differs, as the recording's does.
    let home = sb_js::path::join(&[&dir.path(), "Home"]);
    set_up(&home);
    let world = World {
        logger: create_logger("debug", &format!("{}/log.txt", dir.path())).unwrap(),
        marks: std::cell::Cell::new(0),
        home,
    };
    let mut cases = sb_replay::load_here(&path).unwrap();
    assert!(!cases.is_empty(), "{}: no cases", path.display());
    if cfg!(windows) {
        // Left out on Windows: `util.inspect` cut the path in the message at a length that this
        // system's drive and `\` count against.
        cases.retain(|case| !matches!(&case.expect, Outcome::Ok(value) if cut_path(value)));
        // A path through a file, or a name too long, is `ENOENT` to `stat` there, under Node too.
        for case in &mut cases {
            if let Outcome::Ok(value) = &mut case.expect {
                let shown = stringify_value(value)
                    .replace(
                        "ENOTDIR: not a directory, stat",
                        "ENOENT: no such file or directory, stat",
                    )
                    .replace(
                        "ENAMETOOLONG: name too long, stat",
                        "ENOENT: no such file or directory, stat",
                    );
                // A `\` in a name given to `path.resolve` is a separator there too.
                *value = sb_js::json::parse(&with_slashes(&shown)).unwrap();
            }
        }
    }
    let report = sb_replay::replay(&cases, |case| match case.op.as_str() {
        // This process has a logger: tests/no_logger.rs replays these.
        "noLogger" => case.expect.clone(),
        _ => world.run(case),
    });
    assert!(report.failed == 0, "{}: {report}", path.display());
}

#[test]
fn replays_the_recorded_cases() {
    replay("cases.json");
    if sb_replay::exists(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-speech/W7-SPCH/heldout.json"),
    ) {
        replay("heldout.json");
    }
}
