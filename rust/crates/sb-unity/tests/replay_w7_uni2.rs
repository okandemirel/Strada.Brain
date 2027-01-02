//! Cases recorded from the original (`fixtures/sb-unity/W7-UNI2/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `SB_HELD_OUT` names one more.
//! A PNG the call wrote is compared by what it holds, not by its compressed bytes (`picture`).

#![allow(clippy::unwrap_used)]

mod windows_paths;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_replay::{Case, Outcome, TempDir, object};
use sb_rt::{Task, start};
use sb_unity::agents::tools::unity::generated_asset_guard::{
    outside_assets_error, unusable_sprite_reason,
};
use sb_unity::agents::tools::unity::png_chunk::png_chunk;
use sb_unity::agents::tools::unity::procedural_overwrite::{kept_art_refusal, stamp_procedural};
use sb_unity::agents::tools::unity::sprite_generate::{
    GeneratorOptions, LocalRunnerLike, SpecFor, SpriteGenerateTool, default_negative, is_png_named,
    reads_as_report, split_sprite_target, style_notes_for_prompt,
};
use sb_unity::assets_local::local_model_runner::{
    BatchJob, BatchOutcome, ImageOptions, LocalModelRunner, Outcome as Drew, RunnerError,
    SpawnImpl, SpawnOutput, adopt_downloaded_weights, mesh_bytes_are_usable, model_subprocess_env,
    model_weights_present, served_weights_revision,
};
use sb_unity::assets_local::model_catalog::{
    DeviceCapability, LOCAL_MODEL_CATALOG, LocalModelKind, LocalModelSpec, catalog_for_device,
    default_model_for, get_model_spec, installed_model_for, supported_models,
};
use sb_unity::assets_local::test_hooks::{set_env, set_random};
use sb_unity::assets_local::weights_lock::{
    WeightsPin, WeightsPinOrigin, pin_for, read_weights_lock, record_weights_pin,
};
use sb_unity::core::assets_local_setup::{
    AssetsLocalSetupOptions, SetupConsole, SetupWorld, run_assets_local_setup,
};
use sha2::{Digest as _, Sha256};

// ---- values ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn b(v: bool) -> Value {
    Value::Bool(v)
}
fn n(v: f64) -> Value {
    Value::Number(v)
}
fn a(v: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(v.into_iter().collect())
}
fn strings<T: AsRef<str>>(v: impl IntoIterator<Item = T>) -> Value {
    a(v.into_iter().map(|x| s(x.as_ref())))
}
fn or_null(v: Option<Value>) -> Value {
    v.unwrap_or(Value::Null)
}
fn undefined() -> Value {
    object([("$js", s("undefined"))])
}
fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(key))
}
fn text(v: &Value, key: &str) -> String {
    match get(v, key) {
        Some(Value::String(t)) => t.to_string_lossy(),
        other => panic!("{key} is no string: {other:?}"),
    }
}
fn units(v: &Value, key: &str) -> JsString {
    match get(v, key) {
        Some(Value::String(t)) => t.clone(),
        other => panic!("{key} is no string: {other:?}"),
    }
}
fn flag(v: &Value, key: &str) -> bool {
    matches!(get(v, key), Some(Value::Bool(true)))
}
fn num(v: &Value) -> f64 {
    match v {
        Value::Number(x) => *x,
        other => panic!("no number: {other:?}"),
    }
}
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match get(v, key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}
fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(items) => items,
        other => panic!("no array: {other:?}"),
    }
}
fn str_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.to_string_lossy(),
        other => panic!("no string: {other:?}"),
    }
}
fn unhex(v: &str) -> Vec<u8> {
    v.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
fn hexed(v: &[u8]) -> String {
    v.iter().map(|x| format!("{x:02x}")).collect()
}

// ---- worlds ----------------------------------------------------------------------------------------
struct World {
    _dir: TempDir,
    root: String,
    /// GUIDs the input files held.
    known: Vec<String>,
}

fn guids(text: &str) -> Vec<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut re = RegExp::from_str("[0-9a-f]{32}", "g").unwrap();
    let mut out = Vec::new();
    while let Some(m) = re.exec(&units) {
        out.push(String::from_utf16_lossy(&units[m.index..m.end]));
    }
    out
}

fn replaced(text: &str, pattern: &str, by: impl Fn(&str) -> String) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut re = RegExp::from_str(pattern, "g").unwrap();
    let mut out = String::new();
    let mut from = 0;
    while let Some(m) = re.exec(&units) {
        out.push_str(&String::from_utf16_lossy(&units[from..m.index]));
        out.push_str(&by(&String::from_utf16_lossy(&units[m.index..m.end])));
        from = m.end;
    }
    out.push_str(&String::from_utf16_lossy(&units[from..]));
    out
}

fn build(world: &[Value]) -> World {
    let dir = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut known = Vec::new();
    for entry in world {
        let rel = str_of(&items(entry)[0]);
        let target = format!("{root}/{rel}");
        if rel.ends_with('/') {
            std::fs::create_dir_all(&target).unwrap();
            continue;
        }
        let bytes = unhex(&str_of(&items(entry)[1]));
        known.extend(guids(&String::from_utf8_lossy(&bytes)));
        std::fs::create_dir_all(Path::new(&target).parent().unwrap()).unwrap();
        std::fs::write(&target, bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&target)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
    }
    World {
        _dir: dir,
        root,
        known,
    }
}

impl World {
    fn masked(&self, text: &str) -> String {
        replaced(
            &sb_replay::mask_root(text, &self.root, "$T"),
            "[0-9a-f]{32}",
            |g| {
                if self.known.iter().any(|k| k == g) {
                    g.to_owned()
                } else {
                    "<guid>".to_owned()
                }
            },
        )
    }

    fn content(&self, text: &str) -> String {
        replaced(&self.masked(text), "guid [0-9a-f]{8}…", |all| {
            let head: String = all.chars().skip(5).take(8).collect();
            if self.known.iter().any(|k| k.starts_with(&head)) {
                all.to_owned()
            } else {
                "guid <guid8>…".to_owned()
            }
        })
    }

    /// A value with every string masked, its surrogates kept.
    fn value(&self, v: &Value) -> Value {
        map_strings(v, &|t| match t.to_utf8() {
            Some(t) => JsString::from(self.masked(&t).as_str()),
            None => t.clone(),
        })
    }
}

fn map_strings(v: &Value, f: &dyn Fn(&JsString) -> JsString) -> Value {
    match v {
        Value::String(t) => Value::String(f(t)),
        Value::Array(items) => a(items.iter().map(|x| map_strings(x, f))),
        Value::Object(o) => {
            let mut out = Object::new();
            for (key, item) in o.iter() {
                out.insert(key.clone(), map_strings(item, f));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn tree(root: &str, rel: &str, mask: &dyn Fn(&str) -> String, out: &mut Vec<Value>) {
    let dir = if rel.is_empty() {
        root.to_owned()
    } else {
        format!("{root}/{rel}")
    };
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|x, y| sb_js::cmp16(x, y));
    for name in names {
        let at = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let full = format!("{root}/{at}");
        if std::fs::symlink_metadata(&full).unwrap().is_dir() {
            out.push(a([s(&format!("{at}/"))]));
            tree(root, &at, mask, out);
            continue;
        }
        let bytes = std::fs::read(&full).unwrap();
        out.push(if name.ends_with(".png") || bytes.contains(&0) {
            a([s(&at), s("hex"), s(&hexed(&bytes))])
        } else if name.ends_with(".py") {
            let len = bytes.len();
            a([s(&at), s("py"), n(len as f64)])
        } else {
            a([
                s(&at),
                s("text"),
                s(&mask(&String::from_utf8_lossy(&bytes))),
            ])
        });
    }
}

fn tree_of(root: &str, mask: &dyn Fn(&str) -> String) -> Value {
    let mut out = Vec::new();
    tree(root, "", mask, &mut out);
    a(out)
}

// ---- the fake runner -------------------------------------------------------------------------------
struct Fake {
    root: String,
    script: Value,
    blobs: Rc<HashMap<String, Vec<u8>>>,
    calls: Log,
    at: Cell<usize>,
    batch_at: Cell<usize>,
}

/// Where a case's calls are kept: its own list, or one several calls share, each entry led by
/// the number of the call and masked for its world.
#[derive(Clone, Default)]
struct Log {
    list: Rc<RefCell<Vec<Value>>>,
    tag: Option<(usize, Rc<World>)>,
}

impl Log {
    fn push(&self, call: Value) {
        let call = match &self.tag {
            None => call,
            Some((at, world)) => {
                let mut tagged = vec![n(*at as f64)];
                tagged.extend(items(&world.value(&call)).iter().cloned());
                a(tagged)
            }
        };
        self.list.borrow_mut().push(call);
    }
}

impl Fake {
    fn rel(&self, path: &str) -> String {
        sb_replay::mask_root(path, &self.root, "$T")
    }

    fn put(&self, path: &str, blob: &str) {
        std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        std::fs::write(path, &self.blobs[blob]).unwrap();
    }

    fn step(list: &[Value], at: &Cell<usize>) -> Value {
        let now = at.get();
        at.set(now + 1);
        list[now.min(list.len() - 1)].clone()
    }
}

fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl LocalRunnerLike for Fake {
    fn is_model_installed(&self, id: &str) -> bool {
        self.calls.push(a([s("installed"), s(id)]));
        match get(&self.script, "installed") {
            Some(Value::Array(ids)) => ids.iter().any(|x| str_of(x) == id),
            _ => flag(&self.script, "installed"),
        }
    }

    fn text_to_image(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out_path: String,
        options: ImageOptions,
    ) -> Task<Result<Drew, RunnerError>> {
        self.calls.push(a([
            s("t2i"),
            s(&spec.id),
            js(&prompt),
            s(&self.rel(&out_path)),
            options.negative.as_ref().map_or_else(undefined, js),
            options.size.map_or_else(undefined, n),
            options.remove_background.map_or_else(undefined, b),
            or_null(options.seed.map(n)),
        ]));
        let draw = Fake::step(list(&self.script, "draws"), &self.at);
        if get(&draw, "write").is_some() {
            self.put(&out_path, &text(&draw, "write"));
        }
        if get(&draw, "throws").is_some() {
            return ready(Err(RunnerError(text(&draw, "throws"))));
        }
        ready(Ok(Drew {
            ok: flag(&draw, "ok"),
            detail: units(&draw, "detail"),
        }))
    }

    fn image_to_mesh(
        &self,
        _spec: LocalModelSpec,
        _image_path: String,
        _out_path: String,
    ) -> Task<Result<Drew, RunnerError>> {
        panic!("no case lifts a mesh")
    }

    fn text_to_image_batch(
        &self,
        spec: &LocalModelSpec,
        jobs: &[BatchJob],
        options: &ImageOptions,
    ) -> Option<Task<Result<BatchOutcome, RunnerError>>> {
        if !flag(&self.script, "batch") {
            return None;
        }
        let listed = a(jobs.iter().map(|j| {
            a([
                js(&j.prompt),
                s(&self.rel(&j.out)),
                or_null(j.negative.as_ref().map(js)),
                or_null(j.seed.map(n)),
            ])
        }));
        self.calls.push(a([
            s("batch"),
            s(&spec.id),
            listed,
            options.negative.as_ref().map_or_else(undefined, js),
            options.size.map_or_else(undefined, n),
            options.remove_background.map_or_else(undefined, b),
        ]));
        let plan = Fake::step(list(&self.script, "batches"), &self.batch_at);
        let writes = list(&plan, "writes");
        let mut written = Vec::new();
        for (i, job) in jobs.iter().enumerate() {
            if let Some(Value::String(blob)) = writes.get(i % writes.len()) {
                self.put(&job.out, &blob.to_string_lossy());
                written.push(job.out.clone());
            }
        }
        if get(&plan, "throws").is_some() {
            return Some(ready(Err(RunnerError(text(&plan, "throws")))));
        }
        let kept_background = list(&plan, "kept")
            .iter()
            .filter_map(|i| jobs.get(num(i) as usize).map(|j| j.out.clone()))
            .collect();
        Some(ready(Ok(BatchOutcome {
            ok: flag(&plan, "ok"),
            detail: units(&plan, "detail"),
            written,
            missing: Vec::new(),
            kept_background,
        })))
    }
}

/// The tool of one call over a fake runner that logs what reaches it.
fn tool_of(
    input: &Value,
    root: &str,
    blobs: Rc<HashMap<String, Vec<u8>>>,
    calls: &Log,
) -> SpriteGenerateTool {
    let script = get(input, "script").cloned().unwrap_or_else(|| {
        json::parse(
            r#"{"installed":true,"draws":[{"ok":true,"detail":"ok","write":"art1"}],"batch":false}"#,
        )
        .unwrap()
    });
    let fake = Fake {
        root: root.to_owned(),
        script,
        blobs,
        calls: calls.clone(),
        at: Cell::new(0),
        batch_at: Cell::new(0),
    };
    let available = flag(input, "available");
    let heard = calls.clone();
    let spec_for: Option<SpecFor> = get(input, "spec").map(|spec| {
        let spec = match spec {
            Value::String(id) => Some(id.to_string_lossy()),
            _ => None,
        };
        let heard = calls.clone();
        let answer: SpecFor = Rc::new(move |kind, id| {
            // The overlap cases record no lookup of a spec.
            if heard.tag.is_none() {
                heard.push(a([s("specFor"), s(kind.as_str()), or_null(id.map(s))]));
            }
            spec.as_deref().and_then(get_model_spec).cloned()
        });
        answer
    });
    let device = spec_for.is_none().then_some(DeviceCapability {
        total_ram_gb: 16.0,
        apple_silicon: true,
    });
    SpriteGenerateTool::new(GeneratorOptions {
        local_available: Rc::new(move |kind| {
            heard.push(a([s("available"), s(kind.as_str())]));
            available
        }),
        runner: Some(Rc::new(fake)),
        spec_for,
        device,
    })
}

fn tool_case(input: &Value, blobs: Rc<HashMap<String, Vec<u8>>>) -> Value {
    let world = build(list(input, "world"));
    let calls = Log::default();
    let tool = tool_of(input, &world.root, blobs, &calls);
    let given = get(input, "input").unwrap().as_object().unwrap().clone();
    let context = ToolContext {
        project_path: world.root.clone(),
        read_only: flag(input, "readOnly"),
        ..ToolContext::default()
    };
    set_random(Some(get(input, "random").map_or(0.25, num)));
    let out = sb_rt::run(async move { tool.execute(given, context).await }).unwrap();
    set_random(None);
    let result = match out {
        Ok(out) => object([
            (
                "content",
                match out.content.to_utf8() {
                    Some(t) => s(&world.content(&t)),
                    None => js(&out.content),
                },
            ),
            ("isError", or_null(out.is_error.map(b))),
        ]),
        Err(error) => object([
            ("thrown", s(&world.masked(&error.message))),
            ("name", s(&error.name)),
        ]),
    };
    let calls = world.value(&a(calls.list.borrow().clone()));
    let files = tree_of(&world.root, &|t| world.masked(t));
    object([("result", result), ("calls", calls), ("tree", files)])
}

/// Several calls started together: what reaches their runners, in the order it does.
fn overlap_case(input: &Value, blobs: Rc<HashMap<String, Vec<u8>>>) -> Value {
    let all: Rc<RefCell<Vec<Value>>> = Rc::default();
    set_random(Some(0.25));
    let prepared: Vec<_> = list(input, "jobs")
        .iter()
        .enumerate()
        .map(|(at, job)| {
            let world = Rc::new(build(list(job, "world")));
            let log = Log {
                list: Rc::clone(&all),
                tag: Some((at, Rc::clone(&world))),
            };
            let tool = tool_of(job, &world.root, Rc::clone(&blobs), &log);
            let given = get(job, "input").unwrap().as_object().unwrap().clone();
            (world, log, tool, given)
        })
        .collect();
    sb_rt::run(async move {
        let calls: Vec<_> = prepared
            .into_iter()
            .map(|(world, log, tool, given)| {
                start(async move {
                    let context = ToolContext {
                        project_path: world.root.clone(),
                        ..ToolContext::default()
                    };
                    let out = tool.execute(given, context).await.unwrap();
                    log.push(a([s("done"), or_null(out.is_error.map(b))]));
                })
            })
            .collect();
        for call in calls {
            call.await;
        }
    })
    .unwrap();
    set_random(None);
    a(all.borrow().clone())
}

// ---- the runner over a fake spawn ------------------------------------------------------------------
fn runner_mask(root: &str, value: &str) -> String {
    let value = sb_replay::mask_root(value, root, "$T");
    let value = replaced(&value, r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", |at| {
        if at.starts_with("2026-01-02") {
            at.to_owned()
        } else {
            "<now>".to_owned()
        }
    });
    replaced(&value, r#"[^"\s]*strada-txt2img-[^"\s]*\.json"#, |_| {
        "$TMP/jobs.json".to_owned()
    })
}

fn drew(root: &str, out: &Drew) -> Value {
    object([
        ("ok", b(out.ok)),
        ("detail", runner_string(root, &out.detail)),
    ])
}

fn runner_string(root: &str, v: &JsString) -> Value {
    match v.to_utf8() {
        Some(t) => s(&runner_mask(root, &t)),
        None => js(v),
    }
}

fn batch_result(root: &str, out: &BatchOutcome) -> Value {
    let masked = |v: &[String]| strings(v.iter().map(|x| runner_mask(root, x)));
    object([
        ("ok", b(out.ok)),
        ("detail", runner_string(root, &out.detail)),
        ("written", masked(&out.written)),
        ("missing", masked(&out.missing)),
        ("keptBackground", masked(&out.kept_background)),
    ])
}

fn image_options(v: &Value, lines: &Rc<RefCell<Vec<Value>>>, root: &str) -> ImageOptions {
    let (heard, root) = (Rc::clone(lines), root.to_owned());
    ImageOptions {
        negative: get(v, "negative").map(|x| JsString::from(str_of(x).as_str())),
        size: get(v, "size").map(num),
        steps: get(v, "steps").map(num),
        remove_background: get(v, "removeBackground").map(|_| flag(v, "removeBackground")),
        seed: get(v, "seed").map(num),
        on_progress: Some(Rc::new(move |line: &str| {
            heard.borrow_mut().push(s(&runner_mask(&root, line)));
        })),
    }
}

fn fake_spawn(root: &str, replies: Vec<Value>, calls: Rc<RefCell<Vec<Value>>>) -> SpawnImpl {
    let root = root.to_owned();
    let at = Cell::new(0);
    Rc::new(move |command, args, options| {
        let env = options.env.unwrap_or_default();
        let var = |key: &str| {
            env.iter()
                .find(|(k, _)| k == key)
                .map_or("", |(_, v)| v.as_str())
        };
        let jobs = args.iter().position(|x| x == "--jobs").map(|i| {
            let listed = std::fs::read_to_string(&args[i + 1]).unwrap();
            s(&runner_mask(&root, &listed))
        });
        calls.borrow_mut().push(a([
            s(&runner_mask(&root, &command)),
            strings(args.iter().map(|x| runner_mask(&root, x))),
            n(options.timeout_ms),
            s(&runner_mask(&root, var("HF_HOME"))),
            s(&runner_mask(&root, var("PYTHONPATH"))),
            or_null(jobs),
        ]));
        let reply = replies
            .get(at.get().min(replies.len().saturating_sub(1)))
            .cloned()
            .unwrap_or_else(|| object([("code", n(0.0))]));
        at.set(at.get() + 1);
        for entry in list(&reply, "writes") {
            let target = format!("{root}/{}", str_of(&items(entry)[0]));
            std::fs::create_dir_all(Path::new(&target).parent().unwrap()).unwrap();
            std::fs::write(target, unhex(&str_of(&items(entry)[1]))).unwrap();
        }
        let part = |key: &str| get(&reply, key).map(str_of).unwrap_or_default();
        let answer = if get(&reply, "throws").is_some() {
            Err(RunnerError(part("throws").replace("$T", &root)))
        } else {
            Ok(SpawnOutput {
                code: num(get(&reply, "code").unwrap()) as i64,
                stdout: part("stdout"),
                stderr: part("stderr"),
            })
        };
        ready(answer)
    })
}

fn env_of(pairs: &[(&str, &str)]) -> Option<Vec<(String, String)>> {
    let mut env: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    // Node asks `TEMP` for the temporary folder on Windows.
    if cfg!(windows) {
        let temp = std::env::temp_dir().to_string_lossy().into_owned();
        env.push(("TEMP".to_owned(), temp));
    }
    Some(env)
}

fn runner_case(input: &Value) -> Value {
    let world = build(list(input, "world"));
    let root = world.root.clone();
    set_env(env_of(&[
        ("PATH", "/usr/bin:/bin"),
        ("STRADA_ASSETS_LOCAL_ROOT", &root),
    ]));
    let calls: Rc<RefCell<Vec<Value>>> = Rc::default();
    let lines: Rc<RefCell<Vec<Value>>> = Rc::default();
    let spawn = fake_spawn(&root, list(input, "replies").to_vec(), Rc::clone(&calls));
    let runner = LocalModelRunner::new(spawn);
    let acts = list(input, "acts").to_vec();
    let (heard, at) = (Rc::clone(&lines), root.clone());
    let results = sb_rt::run(async move {
        let mut results = Vec::new();
        for act in &acts {
            let act = items(act);
            let arg = |i: usize| str_of(&act[i]);
            let spec = |i: usize| get_model_spec(&str_of(&act[i])).unwrap().clone();
            let root = at.clone();
            let progress = {
                let (heard, root) = (Rc::clone(&heard), root.clone());
                Some(Rc::new(move |line: &str| {
                    heard.borrow_mut().push(s(&runner_mask(&root, line)));
                }) as Rc<dyn Fn(&str)>)
            };
            let thrown = |e: RunnerError| object([("thrown", s(&runner_mask(&root, &e.0)))]);
            let runner = runner.clone();
            let out = match arg(0).as_str() {
                "installed" => b(runner.is_model_installed(&arg(1))),
                "present" => b(model_weights_present(&spec(1))),
                "adopt" => a(adopt_downloaded_weights(&LOCAL_MODEL_CATALOG)
                    .iter()
                    .map(|w| {
                        let mut o = Object::new();
                        o.insert("modelId", s(&w.model_id));
                        o.insert("outcome", s(w.outcome.as_str()));
                        if let Some(revision) = &w.revision {
                            o.insert("revision", s(revision));
                        }
                        if let Some(detail) = &w.detail {
                            o.insert("detail", s(&runner_mask(&root, detail)));
                        }
                        Value::Object(o)
                    })),
                "install" => {
                    let out = runner.install(spec(1), progress).await;
                    drew(&root, &out)
                }
                "image" => {
                    let options = image_options(&act[2], &heard, &root);
                    let prompt = JsString::from("a \"door\"\n-x");
                    let out = format!("{root}/out/a.png");
                    match runner.text_to_image(spec(1), prompt, out, options).await {
                        Ok(out) => drew(&root, &out),
                        Err(e) => thrown(e),
                    }
                }
                "batch" => {
                    let jobs = items(&act[2])
                        .iter()
                        .enumerate()
                        .map(|(i, o)| {
                            let mut prompt: Vec<u16> = format!("p{i} ").encode_utf16().collect();
                            prompt.push(0xd800);
                            BatchJob {
                                prompt: JsString::from_units(prompt),
                                out: format!("{root}/{}", str_of(o)),
                                negative: (i > 0).then(|| JsString::from("n")),
                                seed: (i > 0).then_some(i as f64),
                            }
                        })
                        .collect();
                    let options = image_options(&act[3], &heard, &root);
                    match runner.text_to_image_batch(spec(1), jobs, options).await {
                        Ok(out) => batch_result(&root, &out),
                        Err(e) => thrown(e),
                    }
                }
                "mesh" => {
                    let (from, to) = (format!("{root}/in.png"), format!("{root}/{}", arg(2)));
                    match runner.image_to_mesh(spec(1), from, to).await {
                        Ok(out) => drew(&root, &out),
                        Err(e) => thrown(e),
                    }
                }
                _ => match runner.ensure_background_removal(None, progress).await {
                    Ok(Ok(())) => object([("ok", b(true))]),
                    Ok(Err(detail)) => {
                        object([("ok", b(false)), ("detail", runner_string(&root, &detail))])
                    }
                    Err(e) => thrown(e),
                },
            };
            results.push(out);
        }
        a(results)
    })
    .unwrap();
    set_env(None);
    let files = tree_of(&root, &|t| runner_mask(&root, t));
    let files = a(items(&files)
        .iter()
        .filter(|f| !str_of(&items(f)[0]).starts_with(".rmbg-ready"))
        .cloned());
    object([
        ("results", results),
        ("calls", a(calls.borrow().clone())),
        ("lines", a(lines.borrow().clone())),
        ("tree", files),
    ])
}

// ---- the setup command -----------------------------------------------------------------------------
fn setup_case(input: &Value) -> Value {
    let world = build(list(input, "world"));
    let bin = TempDir::new().unwrap();
    let python = bin.join("python3");
    std::fs::write(&python, "#!/bin/sh\necho 'no venv here' >&2\nexit 1\n").unwrap();
    sb_log::node_fs::set_mode(&python, 0o755).unwrap();
    set_env(env_of(&[
        ("PATH", &format!("{}:/usr/bin:/bin", bin.path())),
        ("STRADA_ASSETS_LOCAL_ROOT", &world.root),
    ]));
    let said: Rc<RefCell<Vec<Value>>> = Rc::default();
    let line = |kind: &'static str| {
        let (said, root) = (Rc::clone(&said), world.root.clone());
        Rc::new(move |text: &str| {
            said.borrow_mut()
                .push(a([s(kind), s(&sb_replay::mask_root(text, &root, "$T"))]));
        }) as Rc<dyn Fn(&str)>
    };
    let answer = match get(input, "answer") {
        Some(Value::String(t)) => t.to_string_lossy(),
        _ => String::new(),
    };
    let asked = Rc::clone(&said);
    let console = SetupConsole {
        log: line("log"),
        error: line("error"),
        question: Rc::new(move |prompt: &str| {
            asked.borrow_mut().push(a([s("ask"), s(prompt)]));
            ready(answer.clone())
        }),
    };
    let options = get(input, "options").unwrap();
    let options = AssetsLocalSetupOptions {
        model: get(options, "model").map(str_of),
        all_supported: get(options, "allSupported").map(|_| flag(options, "allSupported")),
        non_interactive: get(options, "nonInteractive").map(|_| flag(options, "nonInteractive")),
    };
    let device = DeviceCapability {
        total_ram_gb: num(get(input, "ram").unwrap()),
        apple_silicon: flag(input, "apple"),
    };
    let code = sb_rt::run(async move {
        let world = SetupWorld {
            device,
            runner: Rc::new(LocalModelRunner::default()),
            console,
        };
        start(run_assets_local_setup(options, world)).await
    })
    .unwrap();
    set_env(None);
    let said = a(said.borrow().clone());
    object([("code", n(f64::from(code))), ("said", said)])
}

// ---- small ops -------------------------------------------------------------------------------------
fn pin_value(pin: &WeightsPin) -> Value {
    let mut o = Object::new();
    o.insert("weightsRef", js(&pin.weights_ref));
    o.insert("revision", s(&pin.revision));
    o.insert("recordedAt", js(&pin.recorded_at));
    if let Some(origin) = pin.origin {
        let origin = match origin {
            WeightsPinOrigin::Download => "download",
            WeightsPinOrigin::Disk => "disk",
        };
        o.insert("origin", s(origin));
    }
    Value::Object(o)
}

fn lock_case(input: &Value) -> Value {
    let world = build(list(input, "world"));
    let lock = format!("{}/models.lock.json", world.root);
    let (id, weights_ref) = (text(input, "id"), text(input, "weightsRef"));
    let read = read_weights_lock(&lock);
    let got = read
        .as_ref()
        .ok()
        .and_then(|pins| pin_for(pins, &id, &weights_ref))
        .map(pin_value);
    let shown = match &read {
        Ok(_) => b(true),
        Err(detail) => s(&sb_replay::mask_root(detail, &world.root, "$T")),
    };
    let pin = WeightsPin {
        weights_ref: weights_ref.as_str().into(),
        revision: text(input, "revision"),
        recorded_at: "2026-02-03T04:05:06.007Z".into(),
        origin: Some(WeightsPinOrigin::Download),
    };
    let wrote = match record_weights_pin(&lock, &id, &pin, flag(input, "keep")) {
        Ok(wrote) => b(wrote),
        Err(e) => s(&sb_replay::mask_root(&e.to_string(), &world.root, "$T")),
    };
    let files = tree_of(&world.root, &str::to_owned);
    object([
        ("read", shown),
        ("pin", or_null(got)),
        ("wrote", wrote),
        ("tree", files),
    ])
}

fn catalog_case(input: &Value) -> Value {
    let device = DeviceCapability {
        total_ram_gb: num(get(input, "ram").unwrap()),
        apple_silicon: flag(input, "apple"),
    };
    let installed: Vec<String> = list(input, "installed").iter().map(str_of).collect();
    let kinds = [LocalModelKind::TextToImage, LocalModelKind::ImageTo3d];
    let id = |spec: Option<&LocalModelSpec>| or_null(spec.map(|m| s(&m.id)));
    object([
        (
            "supported",
            strings(supported_models(device).iter().map(|m| m.id.clone())),
        ),
        (
            "catalog",
            a(catalog_for_device(device)
                .iter()
                .map(|(m, fits)| a([s(&m.id), b(*fits)]))),
        ),
        (
            "default",
            a(kinds.iter().map(|k| id(default_model_for(*k, device)))),
        ),
        (
            "installed",
            a(kinds.iter().map(|k| {
                id(installed_model_for(
                    *k,
                    |id| installed.iter().any(|x| x == id),
                    device,
                ))
            })),
        ),
    ])
}

/// The catalog as `JSON.stringify` writes it, the keys taken in the recorded order.
fn specs_case(recorded: &str) -> String {
    let parsed = json::parse(recorded).unwrap();
    let entries = items(&parsed)
        .iter()
        .zip(LOCAL_MODEL_CATALOG.iter())
        .map(|(entry, m)| {
            let recorded = entry.as_object().unwrap();
            // An optional property the original does not have is one the port does not have.
            for (key, held) in [
                ("installMethod", m.install_method.is_some()),
                ("repoUrl", m.repo_url.is_some()),
                ("repoCommit", m.repo_commit.is_some()),
                ("repoRequirements", m.repo_requirements.is_some()),
                ("weightFiles", m.weight_files.is_some()),
                ("weightsRevision", m.weights_revision.is_some()),
            ] {
                assert_eq!(held, recorded.get(key).is_some(), "{} of {}", key, m.id);
            }
            let mut out = Object::new();
            for (key, _) in recorded.iter() {
                let value = match key.to_string_lossy().as_str() {
                    "id" => s(&m.id),
                    "label" => s(&m.label),
                    "kind" => s(m.kind.as_str()),
                    "license" => s(&m.license),
                    "blurb" => s(&m.blurb),
                    "speedHint" => s(&m.speed_hint),
                    "minRamGb" => n(m.min_ram_gb),
                    "diskGb" => n(m.disk_gb),
                    "pipPackages" => strings(&m.pip_packages),
                    "weightsRef" => s(&m.weights_ref),
                    "installMethod" => or_null(m.install_method.as_deref().map(s)),
                    "repoUrl" => or_null(m.repo_url.as_deref().map(s)),
                    "repoCommit" => or_null(m.repo_commit.as_deref().map(s)),
                    "repoRequirements" => or_null(m.repo_requirements.as_deref().map(s)),
                    "weightFiles" => or_null(m.weight_files.as_ref().map(strings)),
                    "weightsRevision" => or_null(m.weights_revision.as_deref().map(s)),
                    other => panic!("an unknown key of a spec: {other}"),
                };
                out.insert(key.clone(), value);
            }
            Value::Object(out)
        });
    json::stringify(&a(entries)).unwrap()
}

fn run(case: &Case, blobs: &Rc<HashMap<String, Vec<u8>>>) -> Outcome {
    let input = &case.input;
    let out = match case.op.as_str() {
        "split" => {
            let (name, dir) = split_sprite_target(&units(input, "name"), &units(input, "dir"));
            object([("name", js(&name)), ("dirRel", js(&dir))])
        }
        "named" => b(is_png_named(&text(input, "file"), &text(input, "name"))),
        "report" => b(reads_as_report(&text(input, "sentence"))),
        "notes" => js(&style_notes_for_prompt(&units(input, "notes"))),
        "mesh" => {
            match mesh_bytes_are_usable(&text(input, "path"), &unhex(&text(input, "bytes"))) {
                Ok(()) => object([("ok", b(true))]),
                Err(why) => object([("ok", b(false)), ("why", s(&why))]),
            }
        }
        "served" => match served_weights_revision(&text(input, "stdout")) {
            Ok(revision) => object([
                ("ok", b(true)),
                ("revision", revision.map_or_else(undefined, |r| s(&r))),
            ]),
            Err(detail) => object([("ok", b(false)), ("detail", s(&detail))]),
        },
        "env" => {
            let pair = |p: &Value| (str_of(&items(p)[0]), str_of(&items(p)[1]));
            let source: Vec<(String, String)> = list(input, "source").iter().map(pair).collect();
            let overrides: Vec<(String, String)> = get(input, "overrides")
                .and_then(Value::as_object)
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), str_of(v)))
                .collect();
            let overrides: Vec<(&str, &str)> = overrides
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let env = model_subprocess_env(&source, &overrides, &text(input, "platform"));
            a(env.iter().map(|(k, v)| a([s(k), s(v)])))
        }
        "catalog" => catalog_case(input),
        "specs" => {
            let Outcome::Ok(Value::String(recorded)) = &case.expect else {
                panic!("specs holds no text");
            };
            s(&specs_case(&recorded.to_string_lossy()))
        }
        "lock" => lock_case(input),
        "tool" => tool_case(input, Rc::clone(blobs)),
        "overlap" => overlap_case(input, Rc::clone(blobs)),
        "negative" => {
            let world = build(list(input, "world"));
            let (root, keep) = (world.root.clone(), flag(input, "keep"));
            s(&sb_rt::run(async move { start(default_negative(root, keep)).await }).unwrap())
        }
        "blobs" => {
            let mut out = Object::new();
            let Outcome::Ok(Value::Object(recorded)) = &case.expect else {
                panic!("blobs holds no object");
            };
            for (name, _) in recorded.iter() {
                out.insert(name.clone(), s(&hexed(&blobs[&name.to_string_lossy()])));
            }
            Value::Object(out)
        }
        "unusable" | "kept" => {
            let blob = hexed(&blobs[&text(input, "blob")]);
            let world = build(&[a([s("a.png"), s(&blob)])]);
            let file = format!("{}/a.png", world.root);
            if case.op == "unusable" {
                or_null(unusable_sprite_reason(&file).map(|r| s(&r)))
            } else {
                or_null(kept_art_refusal(&file, &"Assets/a.png".into()).map(|r| js(&r)))
            }
        }
        "stamp" => s(&hexed(&stamp_procedural(&unhex(&text(input, "png"))))),
        "outside" => {
            let world = build(&[a([s("Assets/"), s("")])]);
            let full = sb_js::path::join(&[&world.root, &text(input, "rel")]);
            let said = outside_assets_error(&world.root, &full, &"asked".into());
            or_null(said.map(|t| {
                s(&sb_replay::mask_root(
                    &t.to_string_lossy(),
                    &world.root,
                    "$T",
                ))
            }))
        }
        "runner" => runner_case(input),
        "setup" => setup_case(input),
        other => panic!("unknown op {other}"),
    };
    Outcome::Ok(out)
}

// ---- written pictures ------------------------------------------------------------------------------

/// A PNG with its `IDAT` data inflated (filter bytes and every pixel) and its procedural stamp
/// held against its own `IDAT`; every other chunk byte for byte. `None` for anything that is not
/// a whole PNG with sound CRCs, which is then compared as it is.
fn picture(png: &[u8]) -> Option<String> {
    let mut rest = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut drawn = Sha256::new();
    let mut out = String::new();
    while !rest.is_empty() {
        let length = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let chunk = rest.get(..length.checked_add(12)?)?;
        let kind = std::str::from_utf8(&chunk[4..8]).ok()?;
        let data = &chunk[8..8 + length];
        if png_chunk(kind, data) != chunk {
            return None;
        }
        let content = match kind {
            "IDAT" => {
                drawn.update(data);
                let mut stream = flate2::read::ZlibDecoder::new(data);
                let mut raw = Vec::new();
                stream.read_to_end(&mut raw).ok()?;
                (stream.total_in() == data.len() as u64).then(|| hexed(&raw))?
            }
            "tEXt" if data.starts_with(b"strada-procedural\0") => {
                let own = hexed(&drawn.clone().finalize());
                let stamped = data[b"strada-procedural\0".len()..] == *own.as_bytes();
                format!("procedural stamp of its own IDAT: {stamped}")
            }
            _ => hexed(data),
        };
        out.push_str(&format!("{kind} {content};"));
        rest = &rest[chunk.len()..];
    }
    Some(out)
}

/// A case's value with each PNG of its file tree read by [`picture`]. One that the case itself
/// handed in stays as bytes: a file the call left alone is compared byte for byte.
fn pictures(v: &Value, given: &HashSet<String>) -> Value {
    match v {
        Value::Array(list) => match list.as_slice() {
            [Value::String(name), Value::String(how), Value::String(hex)]
                if how.to_string_lossy() == "hex"
                    && name.to_string_lossy().ends_with(".png")
                    && !given.contains(&hex.to_string_lossy()) =>
            {
                match picture(&unhex(&hex.to_string_lossy())) {
                    Some(read) => a([list[0].clone(), s("png"), s(&read)]),
                    None => v.clone(),
                }
            }
            _ => a(list.iter().map(|x| pictures(x, given))),
        },
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), pictures(x, given)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

/// Every string of a case's input that is a PNG in hex.
fn handed_in(v: &Value, out: &mut HashSet<String>) {
    match v {
        Value::String(t) => {
            let t = t.to_string_lossy();
            if t.starts_with("89504e47") {
                out.insert(t);
            }
        }
        Value::Array(list) => list.iter().for_each(|x| handed_in(x, out)),
        Value::Object(o) => o.iter().for_each(|(_, x)| handed_in(x, out)),
        _ => {}
    }
}

#[test]
fn recorded_cases_replay() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("log.txt")).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-unity/W7-UNI2");
    let mut files = vec![dir.join("cases.json")];
    if sb_replay::exists(dir.join("heldout.json")) {
        files.push(dir.join("heldout.json"));
    }
    files.extend(std::env::var_os("SB_HELD_OUT").map(Into::into));
    for file in files {
        let blobs: HashMap<String, Vec<u8>> = sb_replay::load_here(&file)
            .unwrap()
            .into_iter()
            .find_map(|case| match (case.op.as_str(), case.expect) {
                ("blobs", Outcome::Ok(Value::Object(ref o))) => Some(
                    o.iter()
                        .map(|(k, v)| (k.to_string_lossy(), unhex(&str_of(v))))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap();
        let blobs = Rc::new(blobs);
        let inputs = |case: &Case| {
            let mut given: HashSet<String> = blobs.values().map(|b| hexed(b)).collect();
            handed_in(&case.input, &mut given);
            given
        };
        let read = |outcome: Outcome, given: &HashSet<String>| match outcome {
            Outcome::Ok(value) => Outcome::Ok(pictures(&value, given)),
            thrown => thrown,
        };
        let mut cases = sb_replay::load_here(&file).unwrap();
        for case in &mut cases {
            let expect = read(case.expect.clone(), &inputs(case));
            case.expect = expect;
        }
        // Left out on Windows, not run: `setup` runs a `#!/bin/sh` fake of `python3`, and must
        // never reach a real one.
        cases.retain(|case| !(cfg!(windows) && case.op == "setup"));
        assert!(!cases.is_empty(), "{}: no cases", file.display());
        let report = sb_replay::replay(&cases, |case| {
            let got = windows_paths::as_recorded(case, run(case, &blobs));
            read(got, &inputs(case))
        });
        assert!(report.failed == 0, "{}: {report}", file.display());
    }
}
