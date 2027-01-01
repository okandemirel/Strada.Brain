//! `core/local-stt-engine.ts`: Whisper on this machine. The two optional packages the original
//! imports are collaborators ([`SttModules`]); FFmpeg is run as the original runs it.
//!
//! The environment (`STT_MODE`, `STT_MODEL`, `STT_CACHE_DIR`) is the host's.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_js::{JsString, to_lower_case, trim};
use sb_log::node_fs::reason;
use sb_log::{Meta, get_logger, runtime_paths};
use sb_net::net::Thrown;
use sb_proc::host::{ExecFileOptions, Host, exec_file};
use sb_rt::common::strada_home_entry::resolve_strada_home_entry_in;
use sb_rt::{Task, race, set_timeout, start, yield_now};

use crate::agents::tools::speech_to_text::{SpeechError, io, logger, trim_value};

/// A typed array of samples.
#[derive(Clone, Debug, PartialEq)]
pub enum Samples {
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Self::F32(s) => s.len(),
            Self::F64(s) => s.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What `WaveFile.getSamples()` hands back: one array, or an `Array` of them.
#[derive(Clone, Debug, PartialEq)]
pub enum WaveSamples {
    One(Samples),
    Channels(Vec<Samples>),
}

/// An instance of `WaveFile`.
pub trait WaveFile {
    fn to_bit_depth(&mut self, depth: &str) -> Result<(), Thrown>;
    fn to_sample_rate(&mut self, rate: f64) -> Result<(), Thrown>;
    fn get_samples(&mut self) -> Result<WaveSamples, Thrown>;
}

/// `new WaveFile(buffer)`.
pub trait WaveFileCtor {
    fn open(&self, audio: &[u8]) -> Result<Box<dyn WaveFile>, Thrown>;
}

/// The pipeline `@huggingface/transformers` makes: what it resolves to, `undefined` included.
pub trait SttPipeline {
    fn run(&self, samples: Samples) -> Task<Result<Value, Thrown>>;
}

/// The exports of `@huggingface/transformers` the engine uses.
pub trait Transformers {
    /// Whether there is an `env` export.
    fn has_env(&self) -> bool;
    /// `env.cacheDir = dir`, which throws where the export does not take it.
    fn set_cache_dir(&self, dir: &str) -> Result<(), Thrown>;
    /// Whether there is a `pipeline` export.
    fn has_pipeline(&self) -> bool;
    fn pipeline(&self, task: &str, model: &str) -> Task<Result<Rc<dyn SttPipeline>, Thrown>>;
}

/// The two dynamic imports; an error is a package that is not there.
pub trait SttModules {
    fn import_transformers(&self) -> Task<Result<Rc<dyn Transformers>, Thrown>>;
    /// `Ok(None)` when the module has no `WaveFile` to be found.
    fn import_wavefile(&self) -> Task<Result<Option<Rc<dyn WaveFileCtor>>, Thrown>>;
}

type Pipeline = Task<Result<Rc<dyn SttPipeline>, Thrown>>;

/// The module's variables.
#[derive(Default)]
struct State {
    transformers: Option<Rc<dyn Transformers>>,
    wave_file: Option<Rc<dyn WaveFileCtor>>,
    deps: Option<Task<Result<bool, SpeechError>>>,
    ffmpeg: Option<Task<Option<String>>>,
    pipeline: Option<Pipeline>,
}

/// The module: the program has one.
#[derive(Clone)]
pub struct LocalSttEngine {
    host: Rc<dyn Host>,
    modules: Rc<dyn SttModules>,
    state: Rc<RefCell<State>>,
}

/// The type, without parameters, lower-cased.
fn base_type(mime_type: &str) -> String {
    to_lower_case(trim(mime_type.split(';').next().unwrap_or_default()))
}

/// What a table of types gives for a name every object has.
fn inherited(base: &str) -> Option<&'static str> {
    match base {
        "constructor" => Some("function Object() { [native code] }"),
        "__proto__" => Some("[object Object]"),
        _ => None,
    }
}

fn mime_to_ext(mime_type: &str) -> &'static str {
    match base_type(mime_type).as_str() {
        "audio/webm" => "webm",
        "audio/ogg" => "ogg",
        "audio/mp4" => "m4a",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/flac" => "flac",
        other => inherited(other).unwrap_or("audio"),
    }
}

/// FFmpeg input options for chat-supplied audio: the demuxer pinned to the declared type and
/// only plain file access allowed. `None` for a type with no known demuxer.
pub fn ffmpeg_input_args(mime_type: &str, input_path: &str) -> Option<Vec<String>> {
    let demuxer = match base_type(mime_type).as_str() {
        "audio/webm" => "webm",
        "audio/ogg" => "ogg",
        "audio/mp4" => "mp4",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/flac" => "flac",
        other => inherited(other)?,
    };
    let args = [
        "-protocol_whitelist",
        "file",
        "-f",
        demuxer,
        "-i",
        input_path,
    ];
    Some(args.map(str::to_owned).into())
}

/// `await execFileAsync(file, args, { timeout })`: the output, or the error's message.
async fn exec_file_async(
    host: &dyn Host,
    file: &str,
    args: &[String],
    timeout: f64,
) -> Result<JsString, String> {
    let done: Task<Result<JsString, String>> = Task::pending();
    let settle = done.clone();
    let options = ExecFileOptions {
        timeout,
        ..ExecFileOptions::default()
    };
    exec_file(host, file, args, options, move |error, stdout, _| {
        settle.settle(match error {
            Some(error) => Err(error.message),
            None => Ok(stdout),
        });
    })
    .map_err(|e| e.to_string())?;
    done.await
}

/// `os.tmpdir()`.
fn tmpdir(env: &runtime_paths::Env) -> String {
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(|name| env.get(name).cloned());
    }
    let set = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| env.get(*name).filter(|v| !v.is_empty()));
    let dir = set.map_or("/tmp", String::as_str);
    match dir.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => dir.to_owned(),
    }
}

/// `mkdtemp(prefix)`.
fn mkdtemp(prefix: &str) -> Result<String, SpeechError> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let failed = |error: &std::io::Error| {
        SpeechError::thrown(
            "Error",
            format!("{}, mkdtemp '{prefix}XXXXXX'", reason(error)),
        )
    };
    let mut tries = 0;
    loop {
        let mut random = [0u8; 6];
        getrandom::fill(&mut random).map_err(|e| SpeechError::thrown("Error", e.to_string()))?;
        let mut path = prefix.to_owned();
        for byte in random {
            let letter = LETTERS.get(usize::from(byte) % LETTERS.len());
            path.push(char::from(letter.copied().unwrap_or(b'A')));
        }
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(failed(&e)),
        }
    }
}

/// The samples of the `data` chunk of a `pcm_f32le` WAV file; `None` for anything else.
fn extract_pcm_from_f32le_wav(wav: &[u8]) -> Result<Option<Samples>, SpeechError> {
    let u16_at = |at: usize| {
        wav.get(at..at + 2)
            .and_then(|b| b.try_into().ok())
            .map(u16::from_le_bytes)
    };
    if wav.len() < 44 || !wav.starts_with(b"RIFF") {
        return Ok(None);
    }
    // IEEE float, 32 bits.
    if u16_at(20) != Some(3) || u16_at(34) != Some(32) {
        return Ok(None);
    }
    for i in 12..wav.len() - 8 {
        if wav.get(i..i + 4) != Some(b"data") {
            continue;
        }
        let size = wav
            .get(i + 4..i + 8)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes);
        let offset = i + 8;
        let end = offset.saturating_add(size as usize).min(wav.len());
        let pcm = wav.get(offset..end).unwrap_or_default();
        if pcm.len() % 4 != 0 {
            return Err(SpeechError::thrown(
                "RangeError",
                "byte length of Float32Array should be a multiple of 4",
            ));
        }
        let (quads, _) = pcm.as_chunks::<4>();
        let samples = quads.iter().map(|b| f32::from_le_bytes(*b)).collect();
        return Ok(Some(Samples::F32(samples)));
    }
    Ok(None)
}

/// The plain average of two channels, into the first.
fn merge(left: &mut Samples, right: &Samples) {
    let at = |i: usize| match right {
        Samples::F32(s) => s.get(i).map_or(0.0, |v| f64::from(*v)),
        Samples::F64(s) => s.get(i).copied().unwrap_or(0.0),
    };
    match left {
        Samples::F32(s) => {
            for (i, v) in s.iter_mut().enumerate() {
                *v = ((f64::from(*v) + at(i)) / 2.0) as f32;
            }
        }
        Samples::F64(s) => {
            for (i, v) in s.iter_mut().enumerate() {
                *v = (*v + at(i)) / 2.0;
            }
        }
    }
}

impl LocalSttEngine {
    pub fn new(host: Rc<dyn Host>, modules: Rc<dyn SttModules>) -> Self {
        LocalSttEngine {
            host,
            modules,
            state: Rc::default(),
        }
    }

    fn env(&self) -> runtime_paths::Env {
        self.host.env().into_iter().collect()
    }

    /// `process.env[name]`.
    pub(crate) fn env_var(&self, name: &str) -> Option<String> {
        self.env().remove(name)
    }

    pub fn stt_mode(&self) -> String {
        let set = self.env_var("STT_MODE");
        trim(&to_lower_case(set.as_deref().unwrap_or("auto"))).to_owned()
    }

    fn stt_model(&self) -> String {
        let set = self.env_var("STT_MODEL");
        set.as_deref()
            .map(trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("onnx-community/whisper-tiny.en")
            .to_owned()
    }

    fn stt_cache_dir(&self) -> String {
        let env = self.env();
        match env.get("STT_CACHE_DIR").map(|v| trim(v)) {
            Some(raw) if !raw.is_empty() => sb_js::path::resolve(&[raw], || {
                std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }),
            _ => {
                let home = env
                    .get("HOME")
                    .cloned()
                    .unwrap_or_else(runtime_paths::home_dir);
                resolve_strada_home_entry_in(&env, &home, &["models"])
            }
        }
    }

    async fn do_detect_ffmpeg(self) -> Option<String> {
        let command = if self.host.platform() == "win32" {
            "where"
        } else {
            "which"
        };
        let args = ["ffmpeg".to_owned()];
        let found = exec_file_async(self.host.as_ref(), command, &args, 5_000.0).await;
        let stdout = found.ok()?.to_string_lossy();
        let first = trim(trim(&stdout).split('\n').next().unwrap_or_default());
        (!first.is_empty()).then(|| first.to_owned())
    }

    fn detect_ffmpeg(&self) -> Task<Option<String>> {
        if let Some(found) = &self.state.borrow().ffmpeg {
            return found.clone();
        }
        let detection = start(self.clone().do_detect_ffmpeg());
        self.state.borrow_mut().ffmpeg = Some(detection.clone());
        detection
    }

    async fn do_load_dependencies(self) -> Result<bool, SpeechError> {
        let imported = match self.modules.import_transformers().await {
            Ok(transformers) if transformers.has_env() => transformers
                .set_cache_dir(&self.stt_cache_dir())
                .map(|()| transformers),
            imported => imported,
        };
        match imported {
            Ok(transformers) => self.state.borrow_mut().transformers = Some(transformers),
            Err(_) => {
                logger()?.debug(
                    "@huggingface/transformers not installed — local STT disabled",
                    None,
                )?;
                return Ok(false);
            }
        }

        match self.modules.import_wavefile().await {
            Ok(ctor) => self.state.borrow_mut().wave_file = ctor,
            Err(_) => logger()?.debug(
                "wavefile not installed — WAV-only local conversion unavailable",
                None,
            )?,
        }

        Ok(true)
    }

    fn load_dependencies(&self) -> Task<Result<bool, SpeechError>> {
        if let Some(loading) = &self.state.borrow().deps {
            return loading.clone();
        }
        let loading = start(self.clone().do_load_dependencies());
        self.state.borrow_mut().deps = Some(loading.clone());
        loading
    }

    async fn do_create_pipeline(self) -> Result<Rc<dyn SttPipeline>, Thrown> {
        let transformers = self.state.borrow().transformers.clone();
        let Some(transformers) = transformers.filter(|t| t.has_pipeline()) else {
            return Err(Thrown::error("transformers.js not loaded"));
        };
        let model = self.stt_model();
        let logger = get_logger().map_err(|e| Thrown::error(e.to_string()))?;
        let meta = || {
            let mut meta = Meta::new();
            meta.insert("model", model.as_str());
            Some(meta)
        };
        let failed = |e: sb_js::JsError| Thrown::named("RangeError", e.message);
        logger
            .info(
                "Loading local Whisper model (first use may download ~40-150 MB)",
                meta(),
            )
            .map_err(failed)?;
        let pipeline = transformers
            .pipeline("automatic-speech-recognition", &model)
            .await?;
        logger
            .info("Local Whisper model ready", meta())
            .map_err(failed)?;
        Ok(pipeline)
    }

    fn get_or_create_pipeline(&self) -> Pipeline {
        if let Some(pipeline) = &self.state.borrow().pipeline {
            return pipeline.clone();
        }
        let created = start(self.clone().do_create_pipeline());
        // A failed load is forgotten, so that the next call tries again. The first to wait, this
        // runs before those who asked for the pipeline go on.
        let (engine, loading) = (self.clone(), created.clone());
        start(async move {
            if loading.await.is_err() {
                engine.state.borrow_mut().pipeline = None;
            }
        });
        self.state.borrow_mut().pipeline = Some(created.clone());
        created
    }

    /// Converts audio to 16 kHz mono with FFmpeg.
    async fn convert_with_ffmpeg(
        &self,
        audio: &[u8],
        mime_type: &str,
    ) -> Result<Option<Samples>, SpeechError> {
        let Some(ffmpeg) = self.detect_ffmpeg().await else {
            return Ok(None);
        };

        let prefix = sb_js::path::join(&[&tmpdir(&self.env()), "strada-stt-"]);
        let dir = io(mkdtemp(&prefix)).await?;

        let converted = async {
            let input = sb_js::path::join(&[&dir, &format!("input.{}", mime_to_ext(mime_type))]);
            let output = sb_js::path::join(&[&dir, "output.wav"]);
            let Some(mut args) = ffmpeg_input_args(mime_type, &input) else {
                return Ok(None);
            };

            let failed = |error: std::io::Error, call: String| {
                SpeechError::thrown("Error", format!("{}, {call}", reason(&error)))
            };
            io(std::fs::write(&input, audio))
                .await
                .map_err(|e| failed(e, format!("open '{input}'")))?;

            let options = [
                "-ar",
                "16000",
                "-ac",
                "1",
                "-c:a",
                "pcm_f32le",
                "-f",
                "wav",
                "-y",
            ];
            args.extend(options.map(str::to_owned));
            args.push(output.clone());
            exec_file_async(self.host.as_ref(), &ffmpeg, &args, 30_000.0)
                .await
                .map_err(|message| SpeechError::thrown("Error", message))?;

            let wav = io(std::fs::read(&output))
                .await
                .map_err(|e| failed(e, format!("open '{output}'")))?;
            extract_pcm_from_f32le_wav(&wav)
        }
        .await;
        let _ = io(std::fs::remove_dir_all(&dir)).await;
        converted
    }

    /// Converts a WAV file with `wavefile`, without FFmpeg.
    fn convert_wav_direct(&self, audio: &[u8]) -> Option<Samples> {
        let ctor = self.state.borrow().wave_file.clone()?;
        let mut wav = ctor.open(audio).ok()?;
        wav.to_bit_depth("32f").ok()?;
        wav.to_sample_rate(16000.0).ok()?;
        match wav.get_samples().ok()? {
            WaveSamples::One(samples) => Some(samples),
            WaveSamples::Channels(channels) => {
                let mut channels = channels.into_iter();
                let mut left = channels.next()?;
                if let Some(right) = channels.next() {
                    merge(&mut left, &right);
                }
                Some(left)
            }
        }
    }

    /// `wavefile` for WAV, then FFmpeg for every format.
    async fn audio_to_float32(
        &self,
        audio: &[u8],
        mime_type: &str,
    ) -> Result<Option<Samples>, SpeechError> {
        if matches!(base_type(mime_type).as_str(), "audio/wav" | "audio/x-wav")
            && let Some(direct) = self.convert_wav_direct(audio)
        {
            return Ok(Some(direct));
        }
        let (engine, audio, mime_type) = (self.clone(), audio.to_vec(), mime_type.to_owned());
        start(async move { engine.convert_with_ffmpeg(&audio, &mime_type).await }).await
    }

    /// The transcribed text, or `None` when local transcription is unavailable or fails.
    pub async fn transcribe_local(
        &self,
        audio: &[u8],
        mime_type: &str,
    ) -> Result<Option<JsString>, SpeechError> {
        let mode = self.stt_mode();
        if mode == "disabled" || mode == "cloud" {
            return Ok(None);
        }

        if !self.load_dependencies().await? {
            return Ok(None);
        }

        let logger = logger()?;
        let attempt = async {
            let (engine, bytes, mime) = (self.clone(), audio.to_vec(), mime_type.to_owned());
            let samples =
                start(async move { engine.audio_to_float32(&bytes, &mime).await }).await?;
            let Some(samples) = samples.filter(|s| !s.is_empty()) else {
                let mut meta = Meta::new();
                meta.insert("mimeType", mime_type);
                logger.debug("Local STT: could not decode audio to PCM", Some(meta))?;
                return Ok(None);
            };

            let loaded = self.get_or_create_pipeline().await;
            let pipeline = loaded?;

            let work = pipeline.run(samples);
            let deadline: Task<Result<Value, Thrown>> = Task::pending();
            let expired = deadline.clone();
            let timer = set_timeout(30_000.0, move || {
                expired.settle(Err(Thrown::error("Local STT timeout (30 s)")));
            });
            let won = race(vec![work, deadline]).await;
            timer.clear();
            // `.finally(...)` waits for what its callback gave before it passes the result on.
            for _ in 0..3 {
                yield_now().await;
            }
            let result = won.value?;

            // `result?.text?.trim() ?? ""`.
            let text = match result {
                Value::Object(ref o) => o.get("text").cloned().unwrap_or(Value::Undefined),
                _ => Value::Undefined,
            };
            let text = match text {
                Value::Undefined | Value::Null => JsString::from(""),
                text => trim_value(&text, "result?.text?")?,
            };
            if !text.units().is_empty() {
                let mut meta = Meta::new();
                meta.insert("mimeType", mime_type);
                meta.insert("chars", text.units().len() as f64);
                logger.debug("Local STT transcription completed", Some(meta))?;
            }
            Ok::<_, SpeechError>(Some(text).filter(|t| !t.units().is_empty()))
        };
        match attempt.await {
            Ok(text) => Ok(text),
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error.message_js());
                meta.insert("mimeType", mime_type);
                logger.warn("Local STT transcription failed", Some(meta))?;
                Ok(None)
            }
        }
    }
}
