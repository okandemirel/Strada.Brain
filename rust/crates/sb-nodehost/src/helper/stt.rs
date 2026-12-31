//! [`NodeSttModules`]: `@huggingface/transformers` and `wavefile` as the helper holds them.
//! Samples and audio cross the pipe as base64 of their bytes (little endian), which keeps every
//! bit of every sample.

use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sb_js::json::{Object, Value};
use sb_net::net::Thrown;
use sb_rt::{Task, start};
use sb_speech::core::local_stt_engine::{
    Samples, SttModules, SttPipeline, Transformers, WaveFile, WaveFileCtor, WaveSamples,
};

use super::Helper;
use super::strada::{args, done};
use crate::core::strada_mcp_tool_loader::McpThrown;

fn thrown(error: McpThrown) -> Thrown {
    Thrown::named("Error", error.message)
}

/// The optional speech packages for the product.
pub struct NodeSttModules {
    helper: Helper,
}

impl NodeSttModules {
    /// The packages are those `import()` finds from the helper's script; the helper starts with
    /// the first of the two imports.
    pub fn new(helper: Helper) -> Self {
        NodeSttModules { helper }
    }
}

impl SttModules for NodeSttModules {
    fn import_transformers(&self) -> Task<Result<Rc<dyn Transformers>, Thrown>> {
        let helper = self.helper.clone();
        let reply = helper.call_async("sttImportTransformers", args([]));
        start(async move {
            let reply = reply.await.map_err(thrown)?;
            let flag = |key: &str| {
                let members = reply.as_object();
                members.and_then(|m| m.get(key)).and_then(Value::as_bool) == Some(true)
            };
            Ok(Rc::new(NodeTransformers {
                has_env: flag("hasEnv"),
                has_pipeline: flag("hasPipeline"),
                cache_dir: std::cell::RefCell::default(),
                helper,
            }) as Rc<dyn Transformers>)
        })
    }

    fn import_wavefile(&self) -> Task<Result<Option<Rc<dyn WaveFileCtor>>, Thrown>> {
        let helper = self.helper.clone();
        let reply = helper.call_async("sttImportWavefile", args([]));
        start(async move {
            let found = reply.await.map_err(thrown)? == Value::Bool(true);
            Ok(found.then(|| Rc::new(NodeWaveFileCtor(helper)) as Rc<dyn WaveFileCtor>))
        })
    }
}

struct NodeTransformers {
    helper: Helper,
    has_env: bool,
    has_pipeline: bool,
    cache_dir: std::cell::RefCell<Option<String>>,
}

impl Transformers for NodeTransformers {
    fn has_env(&self) -> bool {
        self.has_env
    }

    fn set_cache_dir(&self, dir: &str) -> Result<(), Thrown> {
        self.cache_dir.replace(Some(dir.to_owned()));
        let set = self
            .helper
            .call("sttCacheDir", args([("cacheDir", dir.into())]));
        // Where the helper is lost, the pipeline's own call carries the folder to the next one.
        done(set).map_err(thrown)
    }

    fn has_pipeline(&self) -> bool {
        self.has_pipeline
    }

    fn pipeline(&self, task: &str, model: &str) -> Task<Result<Rc<dyn SttPipeline>, Thrown>> {
        let mut made = Object::new();
        made.insert("handle", self.helper.next_id() as f64);
        made.insert("task", task);
        made.insert("model", model);
        if let Some(dir) = self.cache_dir.borrow().as_deref() {
            made.insert("cacheDir", dir);
        }
        let helper = self.helper.clone();
        let reply = helper.call_async("sttPipeline", Value::from(made.clone()));
        start(async move {
            reply.await.map_err(thrown)?;
            Ok(Rc::new(NodePipeline { helper, made }) as Rc<dyn SttPipeline>)
        })
    }
}

struct NodePipeline {
    helper: Helper,
    /// What made it: a helper started later is given this with the samples.
    made: Object,
}

fn encode(samples: &Samples) -> (&'static str, String) {
    match samples {
        Samples::F32(s) => {
            let bytes: Vec<u8> = s.iter().flat_map(|v| v.to_le_bytes()).collect();
            ("f32", STANDARD.encode(bytes))
        }
        Samples::F64(s) => {
            let bytes: Vec<u8> = s.iter().flat_map(|v| v.to_le_bytes()).collect();
            ("f64", STANDARD.encode(bytes))
        }
    }
}

fn decode(samples: &Value) -> Option<Samples> {
    let members = samples.as_object()?;
    let text = |key: &str| members.get(key).and_then(Value::as_str);
    let bytes = STANDARD.decode(text("bytes")?.to_string_lossy()).ok()?;
    Some(if text("kind")?.to_string_lossy() == "f32" {
        let (quads, _) = bytes.as_chunks::<4>();
        Samples::F32(quads.iter().map(|b| f32::from_le_bytes(*b)).collect())
    } else {
        let (eights, _) = bytes.as_chunks::<8>();
        Samples::F64(eights.iter().map(|b| f64::from_le_bytes(*b)).collect())
    })
}

impl SttPipeline for NodePipeline {
    fn run(&self, samples: Samples) -> Task<Result<Value, Thrown>> {
        let (kind, bytes) = encode(&samples);
        let mut members = self.made.clone();
        members.insert("kind", kind);
        members.insert("bytes", bytes.as_str());
        let reply = self.helper.call_async("sttRun", Value::from(members));
        start(async move { reply.await.map_err(thrown) })
    }
}

struct NodeWaveFileCtor(Helper);

impl WaveFileCtor for NodeWaveFileCtor {
    fn open(&self, audio: &[u8]) -> Result<Box<dyn WaveFile>, Thrown> {
        let handle = self.0.next_id();
        let members = args([
            ("handle", (handle as f64).into()),
            ("bytes", STANDARD.encode(audio).as_str().into()),
        ]);
        self.0.call("sttWaveOpen", members).map_err(thrown)?;
        Ok(Box::new(NodeWaveFile {
            helper: self.0.clone(),
            handle,
        }))
    }
}

struct NodeWaveFile {
    helper: Helper,
    handle: u64,
}

impl NodeWaveFile {
    fn step(&self, method: &str, argument: Value) -> Result<(), Thrown> {
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("method", method.into()),
            ("argument", argument),
        ]);
        self.helper.call("sttWaveStep", members).map_err(thrown)?;
        Ok(())
    }
}

impl WaveFile for NodeWaveFile {
    fn to_bit_depth(&mut self, depth: &str) -> Result<(), Thrown> {
        self.step("toBitDepth", depth.into())
    }

    fn to_sample_rate(&mut self, rate: f64) -> Result<(), Thrown> {
        self.step("toSampleRate", rate.into())
    }

    fn get_samples(&mut self) -> Result<WaveSamples, Thrown> {
        let members = args([("handle", (self.handle as f64).into())]);
        let reply = self
            .helper
            .call("sttWaveSamples", members)
            .map_err(thrown)?;
        let members = reply.as_object();
        if let Some(channels) = members
            .and_then(|m| m.get("channels"))
            .and_then(Value::as_array)
        {
            // A channel that is not there ends the list.
            return Ok(WaveSamples::Channels(
                channels.iter().map_while(decode).collect(),
            ));
        }
        members
            .and_then(|m| m.get("samples"))
            .and_then(decode)
            .map(WaveSamples::One)
            .ok_or_else(|| Thrown::error("no samples"))
    }
}

impl Drop for NodeWaveFile {
    fn drop(&mut self) {
        let members = args([("handle", (self.handle as f64).into())]);
        self.helper.notify("waveRelease", members);
    }
}
