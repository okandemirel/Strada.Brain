//! `agents/tools/speech-to-text.ts`: transcription through the Whisper API.

use sb_js::json::truthy;
use std::fs::File;
use std::io::Read;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value, parse};
use sb_js::number::{number_to_string, parse_int};
use sb_js::{DepthGuard, JsError, JsString, template_string, to_lower_case, trim_units};
use sb_log::node_fs::{named, null_byte_path, reason};
use sb_log::{Logger, Meta, get_logger, sanitize_secrets};
use sb_net::common::fetch_with_retry::{FetchWithRetryOptions, fetch_with_retry};
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_net::utils::media_processor::{MediaNet, is_url_safe_to_fetch};
use sb_rt::{AbortController, AbortReason, Task, set_immediate, set_timeout, start, yield_now};
use sb_security::security::browser_security::{
    FetchBody, FetchError, FetchWithPolicyOptions, fetch_with_policy,
};

/// Whisper API limit.
const MAX_AUDIO_SIZE_MB: u32 = 25;
const MAX_BYTES: f64 = 25.0 * 1024.0 * 1024.0;
const AUDIO_DOWNLOAD_TIMEOUT_MS: f64 = 60_000.0;

const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const OPENAI_MODEL: &str = "whisper-1";

/// What the tool throws; `Display` is the original's message.
#[derive(Clone, Debug, thiserror::Error)]
pub enum SpeechError {
    #[error("Audio URL blocked by SSRF protection")]
    Blocked,
    #[error("Audio download failed: HTTP {0}")]
    DownloadStatus(String),
    #[error("Audio file exceeds {MAX_AUDIO_SIZE_MB}MB limit")]
    TooLarge,
    #[error("Audio file exceeds {MAX_AUDIO_SIZE_MB}MB limit ({0} bytes)")]
    TooLargeBytes(String),
    #[error("Path traversal blocked: audio path must be within the project directory")]
    Traversal,
    #[error("Unsupported audio format: .{}", .0.to_string_lossy())]
    UnsupportedFormat(JsString),
    /// What something underneath threw, with its own name and message.
    #[error("{}", .message.to_string_lossy())]
    Thrown { name: String, message: JsString },
}

impl SpeechError {
    pub fn message_js(&self) -> JsString {
        match self {
            Self::Thrown { message, .. } => message.clone(),
            Self::UnsupportedFormat(ext) => {
                let mut message = JsString::from("Unsupported audio format: .");
                message.push(ext);
                message
            }
            other => other.to_string().into(),
        }
    }

    pub(crate) fn thrown(name: &str, message: impl Into<JsString>) -> Self {
        Self::Thrown {
            name: name.to_owned(),
            message: message.into(),
        }
    }

    pub(crate) fn type_error(message: impl Into<JsString>) -> Self {
        Self::thrown("TypeError", message)
    }
}

impl From<Thrown> for SpeechError {
    fn from(thrown: Thrown) -> Self {
        Self::thrown(thrown.name(), thrown.message_js())
    }
}

impl From<JsError> for SpeechError {
    fn from(error: JsError) -> Self {
        Self::thrown(&format!("{:?}", error.kind), error.message)
    }
}

impl From<SpeechError> for AppError {
    fn from(error: SpeechError) -> Self {
        let mut out = AppError::new(error.message_js().to_string_lossy());
        if let SpeechError::Thrown { name, .. } = error {
            out.name = name;
        }
        out
    }
}

pub(crate) fn logger() -> Result<&'static Logger, SpeechError> {
    get_logger().map_err(|e| SpeechError::thrown("Error", e.to_string()))
}

/// Strips the token of a Telegram-style bot URL for safe logging.
fn sanitize_url_for_log(url: &JsString) -> JsString {
    const BOT: [u16; 4] = [b'/' as u16, b'b' as u16, b'o' as u16, b't' as u16];
    let units = url.units();
    let mut from = 0;
    while let Some(at) = units
        .get(from..)
        .and_then(|rest| rest.windows(4).position(|w| w == BOT))
        .map(|at| at + from)
    {
        let after = units.get(at + 4..).unwrap_or_default();
        let slash = after.iter().position(|u| *u == u16::from(b'/'));
        if let Some(end) = slash.filter(|end| *end > 0) {
            let mut out = url.slice(0, i64::try_from(at).ok());
            out.push_str("/bot****/");
            let tail = i64::try_from(at + 4 + end + 1).unwrap_or(i64::MAX);
            out.push(&url.slice(tail, None));
            return out;
        }
        from = at + 1;
    }
    url.clone()
}

/// A property read of `null` or `undefined`.
pub(crate) fn no_property(value: &Value, property: &str) -> Option<SpeechError> {
    let what = match value {
        Value::Undefined => "undefined",
        Value::Null => "null",
        _ => return None,
    };
    Some(SpeechError::type_error(format!(
        "Cannot read properties of {what} (reading '{property}')"
    )))
}

/// `<expression>.trim()` on a value the types call a string.
pub(crate) fn trim_value(value: &Value, expression: &str) -> Result<JsString, SpeechError> {
    if let Some(error) = no_property(value, "trim") {
        return Err(error);
    }
    match value {
        Value::String(text) => Ok(JsString::from_units(trim_units(text.units()).to_vec())),
        _ => Err(SpeechError::type_error(format!(
            "{expression}.trim is not a function"
        ))),
    }
}

/// `String(value)`.
fn string_of(value: &Value) -> Result<JsString, JsError> {
    string_at(value, &mut DepthGuard::new(3_000))
}

fn string_at(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Array(items) => depth.enter(|depth| {
            let mut out = JsString::new();
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push_str(",");
                }
                if !matches!(item, Value::Undefined | Value::Null) {
                    out.push(&string_at(item, depth)?);
                }
            }
            Ok(out)
        })?,
        other => Ok(template_string(other, depth)?.into()),
    }
}

/// Where [`held`] puts the unpaired surrogates: U+10D800 and on, of private use.
const HELD: u32 = 0x10_0000;

/// Text as a `String` that loses nothing: an unpaired surrogate becomes a character of its own.
fn held(text: &JsString) -> String {
    char::decode_utf16(text.units().iter().copied())
        .map(|c| {
            c.unwrap_or_else(|e| {
                let at = HELD + u32::from(e.unpaired_surrogate());
                char::from_u32(at).unwrap_or(char::REPLACEMENT_CHARACTER)
            })
        })
        .collect()
}

/// [`held`] undone in what was made of `url`, each surrogate as `write` gives it.
fn released(text: &str, url: &JsString, write: impl Fn(u16) -> JsString) -> JsString {
    // Without an unpaired surrogate the private characters are the text's own.
    if url.to_utf8().is_some() {
        return text.into();
    }
    let mut out = JsString::new();
    for c in text.chars() {
        match u32::from(c).checked_sub(HELD).map(u16::try_from) {
            Some(Ok(unit @ 0xd800..=0xdfff)) => out.push(&write(unit)),
            _ => out.push_str(c.encode_utf8(&mut [0; 4])),
        }
    }
    out
}

/// An `fs/promises` call: the work happens at the call, and the answer comes a turn later.
pub(crate) async fn io<T>(done: T) -> T {
    set_immediate().await;
    done
}

/// `await import(...)` of a module of Node's own that is there already: six microtasks.
async fn import() {
    for _ in 0..6 {
        yield_now().await;
    }
}

/// `FormData` with the file and the fields, as undici writes it.
struct Form {
    audio: Vec<u8>,
    fields: Vec<(&'static str, String)>,
}

impl Form {
    fn encode(&self, boundary: &str) -> Vec<u8> {
        let prefix = format!("--{boundary}\r\nContent-Disposition: form-data");
        let mut out = format!(
            "{prefix}; name=\"file\"; filename=\"audio.ogg\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        out.extend_from_slice(&self.audio);
        out.extend_from_slice(b"\r\n");
        for (name, value) in &self.fields {
            let value = value.replace("\r\n", "\n").replace('\r', "\n");
            let value = value.replace('\n', "\r\n");
            out.extend_from_slice(
                format!("{prefix}; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
            );
        }
        out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        out
    }
}

/// `----formdata-undici-0` and eleven random digits.
fn boundary() -> String {
    let mut bytes = [0u8; 8];
    // Without randomness the digits are zeros; a boundary is no secret.
    let _ = getrandom::fill(&mut bytes);
    let number = u64::from_le_bytes(bytes) % 100_000_000_000;
    format!("----formdata-undici-0{number:011}")
}

/// `fetch` with a `FormData` body: every attempt serialises it anew, with its own boundary.
struct MultipartFetch {
    inner: Rc<dyn Fetch>,
    form: Form,
}

impl Fetch for MultipartFetch {
    fn fetch(&self, url: &str, mut init: RequestInit) -> Task<Result<Response, Thrown>> {
        let boundary = boundary();
        init.body = Some(FetchBody::Bytes(self.form.encode(&boundary).into()));
        init.headers.push((
            "content-type".to_owned(),
            format!("multipart/form-data; boundary={boundary}"),
        ));
        self.inner.fetch(url, init)
    }

    fn random(&self) -> f64 {
        self.inner.random()
    }
}

/// What the original reaches by import: the global `fetch` and the pinned transport.
#[derive(Clone)]
pub struct SpeechNet {
    pub fetch: Rc<dyn Fetch>,
    pub media: MediaNet,
}

#[derive(Clone)]
pub struct SpeechToTextTool {
    net: SpeechNet,
    api_key: String,
    base_url: String,
    model: String,
}

impl SpeechToTextTool {
    pub fn new(net: SpeechNet, api_key: impl Into<String>) -> Self {
        Self::with_endpoint(net, api_key, OPENAI_BASE_URL, OPENAI_MODEL)
    }

    pub fn with_endpoint(
        net: SpeechNet,
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            net,
            api_key: api_key.into(),
            base_url: base_url.into(),
            model: model.into(),
        }
    }

    /// `execute`, with `content` as the value the API answered: the types call it a string.
    pub async fn execute_value(
        &self,
        input: &Object,
        context: &ToolContext,
    ) -> Result<(Value, Option<bool>), SpeechError> {
        let logger = logger()?;
        let given = |key| input.get(key).cloned().unwrap_or(Value::Undefined);
        let audio_url = match given("audio_url") {
            Value::Undefined | Value::Null => JsString::from(""),
            value => string_of(&value)?,
        };
        let language = match given("language") {
            value if truthy(&value) => Some(string_of(&value)?),
            _ => None,
        };

        if audio_url.units().is_empty() {
            return Ok((Value::String("audio_url is required".into()), Some(true)));
        }

        let attempt = async {
            let (tool, url, at) = (self.clone(), audio_url.clone(), context.clone());
            let audio = start(async move { tool.fetch_audio(&url, &at).await }).await?;

            if audio.len() as f64 > MAX_BYTES {
                return Ok((
                    Value::String(SpeechError::TooLarge.message_js()),
                    Some(true),
                ));
            }

            let language = language.map(|l| l.to_string_lossy());
            let tool = self.clone();
            let transcript =
                start(async move { tool.transcribe(&audio, language.as_deref()).await }).await?;
            if let Some(error) = no_property(&transcript, "length") {
                return Err(error);
            }
            let length = match &transcript {
                Value::String(s) => Value::Number(s.units().len() as f64),
                Value::Array(items) => Value::Number(items.len() as f64),
                Value::Object(o) => o.get("length").cloned().unwrap_or(Value::Undefined),
                _ => Value::Undefined,
            };
            let mut meta = Meta::new();
            meta.insert("audioUrl", sanitize_url_for_log(&audio_url));
            meta.insert("transcriptLength", length);
            logger.debug("Speech-to-text transcription completed", Some(meta))?;

            Ok::<_, SpeechError>((transcript, None))
        };
        match attempt.await {
            Ok(result) => Ok(result),
            Err(error) => {
                let message = error.message_js();
                let mut meta = Meta::new();
                meta.insert("audioUrl", sanitize_url_for_log(&audio_url));
                meta.insert("error", sanitize_secrets(message.clone())?);
                logger.warn("Speech-to-text failed", Some(meta))?;
                let mut content = JsString::from("Transcription failed: ");
                content.push(&sanitize_secrets(message)?);
                Ok((Value::String(content), Some(true)))
            }
        }
    }

    /// Transcribes raw audio bytes via the Whisper API: `data.text`, whatever it is.
    pub async fn transcribe(
        &self,
        audio: &[u8],
        language: Option<&str>,
    ) -> Result<Value, SpeechError> {
        let mut fields = vec![("model", self.model.clone())];
        if let Some(language) = language.filter(|l| !l.is_empty()) {
            fields.push(("language", language.to_owned()));
        }
        let fetch = Rc::new(MultipartFetch {
            inner: self.net.fetch.clone(),
            form: Form {
                audio: audio.to_vec(),
                fields,
            },
        });

        let response = start(fetch_with_retry(
            fetch,
            format!("{}/audio/transcriptions", self.base_url),
            RequestInit {
                method: Some("POST".to_owned()),
                headers: vec![(
                    "Authorization".to_owned(),
                    format!("Bearer {}", self.api_key),
                )],
                ..RequestInit::default()
            },
            FetchWithRetryOptions {
                max_retries: Some(2.0),
                caller_name: Some("Whisper".to_owned()),
                ..FetchWithRetryOptions::default()
            },
        ))
        .await?;

        // `json()` cuts a second byte order mark, which `text()` here has left.
        let body = response.text().await?;
        let data = parse(body.strip_prefix('\u{feff}').unwrap_or(&body))?;
        if let Some(error) = no_property(&data, "text") {
            return Err(error);
        }
        Ok(match data {
            Value::Object(ref o) => o.get("text").cloned().unwrap_or(Value::Undefined),
            _ => Value::Undefined,
        })
    }

    async fn fetch_audio(
        &self,
        url: &JsString,
        context: &ToolContext,
    ) -> Result<Vec<u8>, SpeechError> {
        let path = held(url);

        if path.starts_with("http://") || path.starts_with("https://") {
            return self.download(url.to_string_lossy()).await;
        }

        // A local file: the path stays within the project directory.
        import().await;
        let cwd = || {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let safe_root = sb_js::path::resolve(&[&context.project_path], cwd);
        let resolved = sb_js::path::resolve(&[&safe_root, &path], cwd);
        if !resolved.starts_with(&format!("{safe_root}{}", sb_js::path::SEP))
            && resolved != safe_root
        {
            return Err(SpeechError::Traversal);
        }

        let ext = to_lower_case(resolved.split('.').next_back().unwrap_or_default());
        const ALLOWED: [&str; 9] = [
            "flac", "mp3", "mp4", "mpeg", "mpga", "m4a", "ogg", "wav", "webm",
        ];
        if !ALLOWED.contains(&ext.as_str()) {
            let ext = released(&ext, url, |unit| JsString::from_units(vec![unit]));
            return Err(SpeechError::UnsupportedFormat(ext));
        }

        import().await;
        if resolved.contains('\0') {
            yield_now().await;
            let message = null_byte_path("path", &resolved);
            let message = released(&message, url, |unit| format!("\\u{unit:x}").into());
            return Err(SpeechError::type_error(message));
        }
        let resolved = released(&resolved, url, |unit| JsString::from_units(vec![unit]));
        let resolved = resolved.to_string_lossy();
        let fs_error = |error: std::io::Error, call: &str| {
            SpeechError::thrown("Error", format!("{}, {call}", reason(&error)))
        };
        let info = io(std::fs::metadata(named(&resolved)))
            .await
            .map_err(|e| fs_error(e, &format!("stat '{resolved}'")))?;
        let size = info.len() as f64;
        if size > MAX_BYTES {
            return Err(SpeechError::TooLargeBytes(number_to_string(size)));
        }
        let mut file = io(File::open(named(&resolved))).await.map_err(|e| {
            // Windows refuses to open a directory; Node opens it and its read fails with `EISDIR`.
            if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied && info.is_dir() {
                fs_error(sb_log::node_fs::node_error("EISDIR"), "read")
            } else {
                fs_error(e, &format!("open '{resolved}'"))
            }
        })?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|e| fs_error(e, "read"))?;
        Ok(data)
    }

    /// The remote branch of `fetchAudio`.
    async fn download(&self, url: String) -> Result<Vec<u8>, SpeechError> {
        if !is_url_safe_to_fetch(&url) {
            return Err(SpeechError::Blocked);
        }
        // `AbortSignal.timeout`, whose timer keeps no process alive.
        let controller = AbortController::new();
        let deadline = controller.clone();
        set_timeout(AUDIO_DOWNLOAD_TIMEOUT_MS, move || {
            deadline.abort(AbortReason::TimedOut);
        })
        .unref();
        let fetched = start(fetch_with_policy(
            self.net.media.transport.clone(),
            url,
            FetchWithPolicyOptions {
                signal: Some(controller.signal().clone()),
                max_redirects: Some(0.0),
                resolver: self.net.media.resolver.clone(),
                ..FetchWithPolicyOptions::default()
            },
        ))
        .await
        .map_err(|error| match error {
            FetchError::Thrown(error) => SpeechError::thrown(&error.name, error.message.as_str()),
            forbidden => SpeechError::thrown("ForbiddenTargetError", forbidden.to_string()),
        })?;

        let status = fetched.response.status;
        let outcome = async {
            if !(200.0..=299.0).contains(&status) {
                return Err(SpeechError::DownloadStatus(number_to_string(status)));
            }
            let header = fetched.response.headers.get("content-length");
            let length = parse_int(header.as_deref().unwrap_or_default(), 10);
            if length > MAX_BYTES {
                return Err(SpeechError::TooLargeBytes(number_to_string(length)));
            }
            // The transport's own response, whose stream is read here.
            let body = fetched
                .response
                .source
                .clone()
                .and_then(|source| source.downcast::<Response>().ok())
                .and_then(|response| response.body.clone());
            start(read_body_within(body)).await
        }
        .await;
        start(fetched.dispose.dispose()).await;
        outcome
    }
}

/// Reads a body into memory, refusing it once it passes the cap; `Content-Length` is optional.
async fn read_body_within(body: Option<sb_net::net::Body>) -> Result<Vec<u8>, SpeechError> {
    let Some(body) = body else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let read = async {
        while let Some(chunk) = body.read().await? {
            if (out.len() + chunk.len()) as f64 > MAX_BYTES {
                return Err(SpeechError::TooLarge);
            }
            out.extend_from_slice(&chunk);
        }
        Ok(())
    }
    .await;
    // `releaseStreamReader`: cancelled and not waited for.
    drop(body.cancel());
    read.map(|()| out)
}

/// `inputSchema`.
fn input_schema() -> Object {
    let property = |description: &str| {
        let mut property = Object::new();
        property.insert("type", "string");
        property.insert("description", description);
        Value::Object(property)
    };
    let mut properties = Object::new();
    properties.insert("audio_url", property("URL or file path to the audio file"));
    properties.insert(
        "language",
        property("ISO 639-1 language code (e.g., 'en', 'tr')"),
    );
    let mut schema = Object::new();
    schema.insert("type", "object");
    schema.insert("properties", Value::Object(properties));
    schema.insert(
        "required",
        Value::Array(vec![Value::String("audio_url".into())]),
    );
    schema
}

#[async_trait::async_trait(?Send)]
impl IToolBase for SpeechToTextTool {
    fn name(&self) -> String {
        "speech_to_text".to_owned()
    }

    fn description(&self) -> String {
        "Transcribe audio to text using OpenAI Whisper API".to_owned()
    }

    fn input_schema(&self) -> Object {
        input_schema()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let (content, is_error) = self.execute_value(&input, &context).await?;
        Ok(ToolExecutionResult {
            content: string_of(&content).unwrap_or_else(|_| "[object Object]".into()),
            is_error,
            metadata: None,
        })
    }
}

impl ITool for SpeechToTextTool {}
