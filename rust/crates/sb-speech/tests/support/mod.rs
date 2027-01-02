//! The recorded world: fake packages, a fake `fetch`, a fake pinned transport, and a host that
//! puts a fake `which` and `ffmpeg` on the PATH.
#![allow(dead_code, unreachable_pub)]

use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_log::LogEntry;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_net::utils::media_processor::MediaNet;
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec, SystemHost};
use sb_replay::object;
use sb_rt::{Task, set_immediate, sleep, start};
use sb_security::security::browser_security::{
    DispatchAgent, FetchBody, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport,
    ResolvedAddress, ResponseHeaders, TargetResolver,
};
use sb_speech::agents::tools::speech_to_text::SpeechNet;
use sb_speech::core::incoming_audio_transcription::IncomingAudioTranscriptionResult;
use sb_speech::core::local_stt_engine::{
    Samples, SttModules, SttPipeline, Transformers, WaveFile, WaveFileCtor, WaveSamples,
};

/// What happened, in order, and what is left of the case's script.
#[derive(Default)]
pub struct Script {
    /// Each call, and how many lines the case had logged before it.
    pub events: RefCell<Vec<(usize, Value)>>,
    /// The log line that opens the case.
    pub mark: RefCell<String>,
    pub spec: RefCell<Value>,
    /// What a case sets in the environment as it goes.
    pub vars: RefCell<Vec<(String, String)>>,
    /// While a case counts microtasks: how many have passed since the call.
    pub tick: RefCell<Option<Value>>,
    /// The tick of each log line, where they are counted.
    pub stamps: RefCell<Vec<Value>>,
    queues: RefCell<std::collections::HashMap<String, VecDeque<Value>>>,
}

pub fn s(text: &str) -> Value {
    Value::String(text.into())
}

/// A property of a recorded value; `{"$js": "undefined"}` is read as what it stands for.
pub fn field(value: &Value, key: &str) -> Value {
    let found = value.get(key).cloned().unwrap_or(Value::Undefined);
    match found.get("$js").and_then(text).as_deref() {
        Some("undefined") => Value::Undefined,
        _ => found,
    }
}

pub fn text(value: &Value) -> Option<String> {
    value.as_str().map(JsString::to_string_lossy)
}

pub fn items(value: &Value) -> Vec<Value> {
    value.as_array().map(<[Value]>::to_vec).unwrap_or_default()
}

pub fn bytes(value: &Value) -> Vec<u8> {
    base64_decode(&text(value).unwrap_or_default())
}

const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_decode(text: &str) -> Vec<u8> {
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0);
    for byte in text.bytes() {
        let Some(digit) = BASE64.iter().position(|b| *b == byte) else {
            break;
        };
        held = (held << 6) | digit as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    out
}

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let held = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(BASE64[(held >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl Script {
    pub fn new(spec: Value) -> Rc<Self> {
        let script = Script::default();
        *script.spec.borrow_mut() = spec;
        Rc::new(script)
    }

    pub fn event(&self, mut parts: Vec<Value>) {
        let lines = self.logged().len();
        if let Some(tick) = self.tick.borrow().clone() {
            parts.insert(0, tick);
        }
        self.events.borrow_mut().push((lines, Value::Array(parts)));
    }

    /// Gives the log lines since the last call the current tick, then goes on to `next`.
    pub fn count(&self, next: Option<Value>) {
        if let Some(tick) = self.tick.borrow().clone() {
            let lines = self.logged().len();
            self.stamps.borrow_mut().resize(lines, tick);
        }
        *self.tick.borrow_mut() = next;
    }

    /// The case's log lines so far.
    pub fn logged(&self) -> Vec<LogEntry> {
        let mark = self.mark.borrow();
        let mut ring = sb_log::get_logger().map_or_else(|_| Vec::new(), |l| l.ring_buffer());
        let at = ring
            .iter()
            .position(|e| e.message.to_string_lossy() == *mark);
        ring.split_off(at.map_or(0, |at| at + 1))
    }

    pub fn spec(&self, key: &str) -> Value {
        field(&self.spec.borrow(), key)
    }

    /// The next step of the list at `keys`, `None` once it is used up.
    fn next(&self, keys: &[&str]) -> Option<Value> {
        self.queues
            .borrow_mut()
            .entry(keys.join("."))
            .or_insert_with(|| {
                let mut at = self.spec.borrow().clone();
                for key in keys {
                    at = field(&at, key);
                }
                items(&at).into()
            })
            .pop_front()
    }
}

/// A `{ok}`, `{reject}`, `{rejectValue}`, `{undefined}` or `{hang}` step.
fn settle(step: Option<Value>, what: &str) -> Task<Result<Value, Thrown>> {
    let done = Task::pending();
    let Some(step) = step else {
        done.settle(Err(Thrown::error(format!("no step left for {what}"))));
        return done;
    };
    if step.get("hang").is_some() {
        return done;
    }
    if let Some(message) = step.get("reject").and_then(text) {
        done.settle(Err(Thrown::error(message)));
    } else if let Some(value) = step.get("rejectValue") {
        done.settle(Err(Thrown::Value(value.clone())));
    } else {
        done.settle(Ok(field(&step, "ok")));
    }
    done
}

pub fn stringify_value(value: &Value) -> String {
    stringify(value).unwrap_or_default()
}

// ── The optional packages ───────────────────────────────────────────────────

pub struct Modules(pub Rc<Script>);

impl SttModules for Modules {
    fn import_transformers(&self) -> Task<Result<Rc<dyn Transformers>, Thrown>> {
        let script = self.0.clone();
        start(async move {
            // A module is evaluated after its file is read, not at the call.
            set_immediate().await;
            script.event(vec![s("import"), s("transformers")]);
            if script.spec("transformers") == Value::Undefined {
                return Err(Thrown::error("not installed"));
            }
            Ok(Rc::new(Fake(script)) as Rc<dyn Transformers>)
        })
    }

    fn import_wavefile(&self) -> Task<Result<Option<Rc<dyn WaveFileCtor>>, Thrown>> {
        let script = self.0.clone();
        start(async move {
            // A module is evaluated after its file is read, not at the call.
            set_immediate().await;
            script.event(vec![s("import"), s("wavefile")]);
            let spec = script.spec("wavefile");
            if spec == Value::Undefined {
                return Err(Thrown::error("not installed"));
            }
            if spec.get("shape").and_then(text).as_deref() == Some("none") {
                return Ok(None);
            }
            Ok(Some(Rc::new(Wave(script, spec)) as Rc<dyn WaveFileCtor>))
        })
    }
}

struct Fake(Rc<Script>);

impl Transformers for Fake {
    fn has_env(&self) -> bool {
        field(&self.0.spec("transformers"), "env") != Value::Bool(false)
    }

    fn set_cache_dir(&self, dir: &str) -> Result<(), Thrown> {
        self.0.event(vec![s("env"), s("cacheDir"), s(dir)]);
        Ok(())
    }

    fn has_pipeline(&self) -> bool {
        field(&self.0.spec("transformers"), "pipeline") != Value::Bool(false)
    }

    fn pipeline(&self, task: &str, model: &str) -> Task<Result<Rc<dyn SttPipeline>, Thrown>> {
        self.0.event(vec![s("pipeline"), s(task), s(model)]);
        let loaded = settle(self.0.next(&["transformers", "loads"]), "load");
        let script = self.0.clone();
        start(async move {
            loaded.await?;
            Ok(Rc::new(Fake(script)) as Rc<dyn SttPipeline>)
        })
    }
}

fn numbers(samples: &Samples) -> (&'static str, Vec<Value>) {
    match samples {
        Samples::F32(v) => (
            "Float32Array",
            v.iter().map(|x| sb_replay::number(f64::from(*x))).collect(),
        ),
        Samples::F64(v) => (
            "Float64Array",
            v.iter().map(|x| sb_replay::number(*x)).collect(),
        ),
    }
}

impl SttPipeline for Fake {
    fn run(&self, samples: Samples) -> Task<Result<Value, Thrown>> {
        let (kind, values) = numbers(&samples);
        self.0.event(vec![s("run"), s(kind), Value::Array(values)]);
        settle(self.0.next(&["transformers", "runs"]), "run")
    }
}

/// The module, or an instance and what it was made to give.
struct Wave(Rc<Script>, Value);

impl Wave {
    fn step(&self, name: &str) -> Result<(), Thrown> {
        self.0.event(vec![s("wave"), s(name)]);
        if self
            .0
            .spec("wavefile")
            .get("throwAt")
            .and_then(text)
            .as_deref()
            == Some(name)
        {
            return Err(Thrown::error(format!("{name} failed")));
        }
        Ok(())
    }
}

impl WaveFileCtor for Wave {
    fn open(&self, audio: &[u8]) -> Result<Box<dyn WaveFile>, Thrown> {
        self.step("new")?;
        self.0
            .event(vec![s("wave"), s("bytes"), s(&base64_encode(audio))]);
        let queued = self.1.get("queue").is_some();
        let made = queued
            .then(|| self.0.next(&["wavefile", "queue"]))
            .flatten();
        let made = made.unwrap_or_else(|| self.1.clone());
        Ok(Box::new(Wave(self.0.clone(), made)))
    }
}

impl WaveFile for Wave {
    fn to_bit_depth(&mut self, depth: &str) -> Result<(), Thrown> {
        self.step(&format!("toBitDepth {depth}"))
    }

    fn to_sample_rate(&mut self, rate: f64) -> Result<(), Thrown> {
        self.step(&format!("toSampleRate {rate}"))
    }

    fn get_samples(&mut self) -> Result<WaveSamples, Thrown> {
        self.step("getSamples")?;
        let spec = &self.1;
        let wide = spec.get("kind").and_then(text).as_deref() == Some("f64");
        let typed = |list: &Value| {
            let values = items(list)
                .iter()
                .map(sb_replay::to_number)
                .collect::<Vec<_>>();
            if wide {
                Samples::F64(values)
            } else {
                Samples::F32(values.into_iter().map(|v| v as f32).collect())
            }
        };
        Ok(match spec.get("channels") {
            Some(channels) => WaveSamples::Channels(items(channels).iter().map(typed).collect()),
            None => WaveSamples::One(typed(&field(spec, "samples"))),
        })
    }
}

// ── fetch ───────────────────────────────────────────────────────────────────

/// Chunks, then zeros, then the failure or the end.
struct Chunks(
    RefCell<VecDeque<Vec<u8>>>,
    std::cell::Cell<usize>,
    Option<Task<Thrown>>,
);

impl BodyStream for Chunks {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let next = self.0.borrow_mut().pop_front().or_else(|| {
            // What is left of a run of zeros.
            let size = self.1.get().min(1 << 20);
            self.1.set(self.1.get() - size);
            (size > 0).then(|| vec![0; size])
        });
        if let (None, Some(broken)) = (&next, &self.2) {
            let broken = broken.clone();
            return start(async move { Err(broken.await) });
        }
        let done = Task::pending();
        done.settle(Ok(next));
        done
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
}

fn response(step: &Value) -> Response {
    broken_response(step, None)
}

/// A response whose body, with `broken`, fails in the end.
fn broken_response(step: &Value, broken: Option<Task<Thrown>>) -> Response {
    let status = step.get("status").map_or(200.0, sb_replay::to_number);
    let mut headers = Headers::new();
    if let Some(given) = step.get("headers").and_then(Value::as_object) {
        for (name, value) in given.iter() {
            headers.push(name.to_string_lossy(), text(value).unwrap_or_default());
        }
    }
    let zeros = step.get("zeros").map(sb_replay::to_number);
    let body = match &broken {
        Some(_) => Some("first".to_owned()),
        None => step.get("body").and_then(text),
    };
    let stream = (zeros.is_some() || body.is_some()).then(|| {
        let chunks = body
            .filter(|b| !b.is_empty())
            .map(|b| b.into_bytes())
            .into_iter()
            .collect();
        let zeros = zeros.map_or(0, |z| z as usize);
        Rc::new(Chunks(RefCell::new(chunks), zeros.into(), broken)) as Rc<dyn BodyStream>
    });
    Response::new(status, headers, stream)
}

fn latin1(data: &[u8]) -> String {
    data.iter().map(|b| char::from(*b)).collect()
}

fn mask_boundary(text: &str) -> String {
    let mut parts = text.split("formdata-undici-0");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = part.chars().take_while(char::is_ascii_digit).count();
        assert_eq!(digits, 11, "a boundary has eleven digits");
        out.push_str("formdata-undici-0<n>");
        out.push_str(rest);
    }
    out
}

struct Net(Rc<Script>);

impl Fetch for Net {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let given = Headers::from_init(&init.headers).unwrap();
        let mut headers: Vec<(String, String)> = init
            .headers
            .iter()
            .map(|(k, _)| (k.to_ascii_lowercase(), given.get(k).unwrap_or_default()))
            .map(|(k, v)| (k, mask_boundary(&v)))
            .collect();
        headers.sort();
        let body = match &init.body {
            Some(FetchBody::Bytes(data)) => mask_boundary(&latin1(data)),
            _ => String::new(),
        };
        self.0.event(vec![
            s("fetch"),
            s(url),
            s(init.method.as_deref().unwrap_or("GET")),
            Value::Array(
                headers
                    .iter()
                    .map(|(k, v)| Value::Array(vec![s(k), s(v)]))
                    .collect(),
            ),
            s(&body),
        ]);
        let step = self
            .0
            .next(&["fetch"])
            .unwrap_or_else(|| object([("status", 400.0.into()), ("body", s("no response left"))]));
        start(async move {
            if let Some(delay) = step.get("delay") {
                sleep(sb_replay::to_number(delay)).await;
            }
            match step.get("error").and_then(text) {
                Some(message) => Err(Thrown::type_error(message)),
                None => Ok(response(&step)),
            }
        })
    }

    fn random(&self) -> f64 {
        0.0
    }
}

// ── The pinned transport ────────────────────────────────────────────────────

struct Agent(Rc<Script>);

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        self.0.event(vec![s("dispose")]);
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
}

struct Seen(Headers);

impl ResponseHeaders for Seen {
    fn get(&self, name: &str) -> Option<String> {
        self.0.get(name)
    }

    fn get_set_cookie(&self) -> Option<Vec<String>> {
        None
    }
}

struct Pinned(Rc<Script>);

impl PinnedTransport for Pinned {
    fn agent(&self, _lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        Rc::new(Agent(self.0.clone()))
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        // `maxRedirects`, which the original's caller states.
        self.0.event(vec![s("policy"), s(url), Value::Number(0.0)]);
        let step = self.0.next(&["policy"]).unwrap_or(Value::Undefined);
        let aborted: Task<Thrown> = Task::pending();
        let abort = aborted.clone();
        let signal = request.signal.unwrap();
        signal.add_listener(move |reason| {
            abort.settle(Thrown::from_reason(reason));
            Ok(())
        });
        if step.get("hang").is_some() {
            return start(async move { Err(AppError::from(aborted.await)) });
        }
        let broken = match step.get("broken").and_then(text) {
            Some(message) => {
                let failure = Task::pending();
                failure.settle(Thrown::type_error(message));
                Some(failure)
            }
            None => step.get("stalls").map(|_| aborted),
        };
        let done = Task::pending();
        done.settle(match step.get("error").and_then(text) {
            Some(message) => Err(AppError::new(message)),
            None => {
                let made = broken_response(&step, broken);
                Ok(FetchResponse {
                    status: made.status,
                    headers: Rc::new(Seen(made.headers.clone())),
                    body: None,
                    source: Some(Rc::new(made) as Rc<dyn Any>),
                })
            }
        });
        done
    }
}

pub fn net(script: &Rc<Script>) -> SpeechNet {
    let resolver: TargetResolver = Rc::new(|_: &str| {
        let done = Task::pending();
        done.settle(Ok(vec![ResolvedAddress {
            address: "93.184.216.34".to_owned(),
            family: 4,
        }]));
        done
    });
    SpeechNet {
        fetch: Rc::new(Net(script.clone())),
        media: MediaNet {
            transport: Rc::new(Pinned(script.clone())),
            resolver: Some(resolver),
        },
    }
}

// ── The host ────────────────────────────────────────────────────────────────

/// The system's host with an environment of the test's own.
pub struct FakeHost {
    pub env: Vec<(String, String)>,
    pub script: Rc<Script>,
}

impl Host for FakeHost {
    fn platform(&self) -> String {
        SystemHost::default().platform()
    }

    fn env(&self) -> Vec<(String, String)> {
        let mut env = self.env.clone();
        for (name, value) in self.script.vars.borrow().iter() {
            env.retain(|(k, _)| k != name);
            env.push((name.clone(), value.clone()));
        }
        env
    }

    fn exec_path(&self) -> String {
        SystemHost::default().exec_path()
    }

    fn exists(&self, path: &str) -> bool {
        SystemHost::default().exists(path)
    }

    fn now(&self) -> f64 {
        SystemHost::default().now()
    }

    fn spawn(&self, mut spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        spec.env.get_or_insert_with(|| self.env());
        SystemHost::default().spawn(spec, listener)
    }

    fn kill(&self, pid: f64, signal: &str) -> bool {
        SystemHost::default().kill(pid, signal)
    }
}

/// The message a case's `text` and `attachments` make.
pub fn message_of(spec: &Value) -> IncomingMessage {
    let attachments = spec.get("attachments").and_then(Value::as_array);
    let attachment = |a: &Value| Attachment {
        r#type: match text(&field(a, "type")).as_deref() {
            Some("audio") => AttachmentType::Audio,
            Some("image") => AttachmentType::Image,
            Some("video") => AttachmentType::Video,
            _ => AttachmentType::File,
        },
        name: text(&field(a, "name")).unwrap_or_default().into(),
        url: text(&field(a, "url")),
        data: text(&field(a, "data")).map(|data| base64_decode(&data)),
        mime_type: text(&field(a, "mimeType")),
        size: a.get("size").map(sb_replay::to_number),
    };
    IncomingMessage {
        channel_type: ChannelType::Web,
        chat_id: "chat-1".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "user-1".to_owned(),
        text: spec
            .get("text")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default(),
        attachments: attachments.map(|list| list.iter().map(attachment).collect()),
        reply_to: None,
        reply_token: None,
        timestamp: 0.0,
    }
}

/// What a case keeps of `transcribeIncomingAudioMessage`'s answer.
pub fn shown_message(result: IncomingAudioTranscriptionResult) -> Value {
    let warning = result.user_warning.map_or(Value::Null, |w| s(&w));
    object([
        ("text", Value::String(result.message.text)),
        ("shouldDrop", Value::Bool(result.should_drop)),
        ("userWarning", warning),
    ])
}

/// What a case keeps of `execute`'s answer.
pub fn shown_answer((content, is_error): (Value, Option<bool>)) -> Value {
    let content = match content {
        Value::Undefined => object([("$js", s("undefined"))]),
        other => other,
    };
    let mut out = object([("content", content)]);
    if let (Value::Object(out), Some(is_error)) = (&mut out, is_error) {
        out.insert("isError", Value::Bool(is_error));
    }
    out
}

pub fn shown_text(text: Option<JsString>) -> Value {
    text.map_or(Value::Null, Value::String)
}

pub mod run;
