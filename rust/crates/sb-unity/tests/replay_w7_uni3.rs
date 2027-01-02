//! Cases recorded from the original (`fixtures/sb-unity/W7-UNI3/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `SB_HELD_OUT` names one more.

#![allow(clippy::unwrap_used)]

mod windows_paths;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_proc::host::{ErrorCode, ExecError, SystemHost, exec_file};
use sb_replay::{Case, Outcome, TempDir, object};
use sb_rt::{Task, start};
use sb_security::security::browser_security::FetchBody;
use sb_unity::agents::tools::unity::asset_store_cloud::{
    PurchasedPackage, UnityAssetStoreClient, UnityAssetStoreLink, create_unity_asset_store_client,
};
use sb_unity::agents::tools::unity::audio_generate::AudioGenerateTool;
use sb_unity::agents::tools::unity::delivery_measure::UnityDeliveryMeasureTool;
use sb_unity::agents::tools::unity::mesh_generate::MeshGenerateTool;
use sb_unity::agents::tools::unity::my_assets_cloud_tool::{MyAssetsCloudTool, mark_downloaded};
use sb_unity::agents::tools::unity::prerender_frames::{
    PrerenderFramesTool, StyleDefaults, StyleInput, build_render_script, resolve_prerender_style,
};
use sb_unity::agents::tools::unity::scene_binding::{
    BindSpriteTool, PlacePrefabTool, sprite_name_table, yaml_scalar, yaml_string,
};
use sb_unity::agents::tools::unity::sprite_generate::{GeneratorOptions, LocalRunnerLike, SpecFor};
use sb_unity::agents::tools::unity::unity_cli_path::resolve_unity_cli_path_in;
use sb_unity::agents::tools::unity::unity_link_runner::{
    HubCloudConfig, SpawnImpl, UnityLinkRunnerOptions, editor_version, installed_editor_versions,
    run_unity_link,
};
use sb_unity::assets_local::local_model_runner::{
    BatchJob, BatchOutcome, ImageOptions, Outcome as Drew, RunnerError,
};
use sb_unity::assets_local::model_catalog::{LocalModelKind, LocalModelSpec, get_model_spec};
use sb_unity::assets_local::test_hooks::set_env;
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
fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()
        .and_then(|o| o.get(key))
        .filter(|v| !matches!(v, Value::Undefined))
}
fn str_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.to_string_lossy(),
        other => panic!("no string: {other:?}"),
    }
}
fn text(v: &Value, key: &str) -> String {
    str_of(get(v, key).unwrap_or_else(|| panic!("no {key}")))
}
fn opt_text(v: &Value, key: &str) -> Option<String> {
    get(v, key).map(str_of)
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
fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(items) => items,
        other => panic!("no array: {other:?}"),
    }
}

/// The recorder writes what JSON would lose as `{"$js": …}`.
fn decoded(v: &Value) -> Value {
    match v {
        Value::Array(values) => a(values.iter().map(decoded)),
        Value::Object(o) => match o.get("$js") {
            Some(Value::String(special)) => match special.to_string_lossy().as_str() {
                "undefined" => Value::Undefined,
                "NaN" => n(f64::NAN),
                "Infinity" => n(f64::INFINITY),
                "-Infinity" => n(f64::NEG_INFINITY),
                _ => n(-0.0),
            },
            _ => {
                let mut out = Object::new();
                for (key, value) in o.iter() {
                    out.insert(key.clone(), decoded(value));
                }
                Value::Object(out)
            }
        },
        other => other.clone(),
    }
}

fn record_of(v: &Value) -> Object {
    match v {
        Value::Object(o) => o.clone(),
        _ => Object::new(),
    }
}

// ---- worlds ----------------------------------------------------------------------------------------
struct World {
    _dir: TempDir,
    root: String,
    given: String,
}

fn bytes_of(content: &str) -> Vec<u8> {
    match content.strip_prefix("hex:") {
        Some(hex) => hex
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect(),
        None => content.as_bytes().to_vec(),
    }
}

fn build(world: &Value) -> World {
    let dir = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut given = String::new();
    for entry in items(world) {
        let rel = str_of(&items(entry)[0]);
        let content = str_of(&items(entry)[1]);
        given.push_str(&content);
        given.push('\n');
        let target = format!("{root}/{rel}");
        if rel.ends_with('/') {
            std::fs::create_dir_all(&target).unwrap();
            continue;
        }
        std::fs::create_dir_all(Path::new(&target).parent().unwrap()).unwrap();
        std::fs::write(&target, bytes_of(&content.replace("$T", &root))).unwrap();
        let file = std::fs::File::options().write(true).open(&target).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
    }
    World {
        _dir: dir,
        root,
        given,
    }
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

/// The mesh tool's own temporary folder as `<tmp>`.
fn scratch_masked(text: &str) -> String {
    if !cfg!(windows) {
        let found = r#"/[^"\\ ]*mesh-local-[A-Za-z0-9]{6}"#;
        return replaced(text, found, |_| "<tmp>".to_owned());
    }
    let found = r#"[A-Za-z]:[^" ]*mesh-local-[A-Za-z0-9]{6}"#;
    let folders = std::cell::RefCell::new(Vec::new());
    replaced(text, found, |folder| {
        folders.borrow_mut().push(folder.replace(r"\\", r"\"));
        String::new()
    });
    folders
        .into_inner()
        .iter()
        .fold(text.to_owned(), |out, folder| {
            sb_replay::mask_root(&out, folder, "<tmp>")
        })
}

impl World {
    fn masked(&self, text: &str) -> String {
        let text = sb_replay::mask_root(&scratch_masked(text), &self.root, "$T");
        let kept = |found: &str, or: &str| {
            if self.given.contains(found) {
                found.to_owned()
            } else {
                or.to_owned()
            }
        };
        let text = replaced(&text, "[0-9a-f]{32}", |g| kept(g, "<guid>"));
        let text = replaced(&text, "guid [0-9a-f]{8}…", |all| {
            let head: String = all.chars().skip(5).take(8).collect();
            if self.given.contains(&head) {
                all.to_owned()
            } else {
                "guid <guid8>…".to_owned()
            }
        });
        let text = replaced(&text, r"\d{15,19}", |id| kept(id, "<fid>"));
        replaced(&text, r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", |_| {
            "<date>".to_owned()
        })
    }

    /// A value as `JSON.stringify` writes it, masked and read back.
    fn masked_value(&self, value: &Value) -> Value {
        json::parse(&self.masked(&json::stringify(value).unwrap())).unwrap()
    }

    fn tree(&self, rel: &str, mask: &dyn Fn(&str) -> String, out: &mut Vec<Value>) {
        let mut names: Vec<String> = std::fs::read_dir(format!("{}/{rel}", self.root))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let at = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let path = format!("{}/{at}", self.root);
            if std::fs::symlink_metadata(&path).unwrap().is_dir() {
                out.push(a([s(&format!("{at}/"))]));
                self.tree(&at, mask, out);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let lower = name.to_ascii_lowercase();
            let binary = [".png", ".wav", ".unitypackage"]
                .iter()
                .any(|ext| lower.ends_with(ext))
                || bytes.contains(&0);
            let sha = |data: &[u8]| {
                Sha256::digest(data)
                    .iter()
                    .fold(String::new(), |mut hex, byte| {
                        let _ = write!(hex, "{byte:02x}");
                        hex
                    })
            };
            if binary {
                out.push(a([
                    s(&at),
                    s("sha"),
                    n(bytes.len() as f64),
                    s(&sha(&bytes)),
                ]));
                continue;
            }
            let text = mask(&String::from_utf8_lossy(&bytes));
            let units = sb_js::len16(&text);
            if units > 1500 {
                out.push(a([
                    s(&at),
                    s("textsha"),
                    n(units as f64),
                    s(&sha(text.as_bytes())),
                ]));
            } else {
                out.push(a([s(&at), s("text"), s(&text)]));
            }
        }
    }

    fn files(&self, mask: &dyn Fn(&str) -> String) -> Value {
        let mut out = Vec::new();
        self.tree("", mask, &mut out);
        a(out)
    }

    fn context(&self, read_only: bool) -> ToolContext {
        ToolContext {
            project_path: self.root.clone(),
            working_directory: self.root.clone(),
            read_only,
            ..ToolContext::default()
        }
    }

    fn home(&self, extra: &[(String, String)]) {
        let mut env = vec![("HOME".to_owned(), self.root.clone())];
        // Node asks `TEMP` for the temporary folder on Windows.
        if cfg!(windows) {
            let temp = std::env::temp_dir().to_string_lossy().into_owned();
            env.push(("TEMP".to_owned(), temp));
        }
        env.extend_from_slice(extra);
        set_env(Some(env));
    }
}

fn block<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(async move { start(future).await }).unwrap()
}

async fn outcome(world: &World, tool: &dyn IToolBase, input: Object, read_only: bool) -> Value {
    match tool.execute(input, world.context(read_only)).await {
        Ok(out) => object([
            ("content", s(&world.masked(&out.content.to_string_lossy()))),
            ("isError", out.is_error.map_or(Value::Null, b)),
        ]),
        Err(error) => object([
            ("thrown", s(&world.masked(&error.message))),
            ("name", s(&error.name)),
        ]),
    }
}

fn tool_case(
    case: &Value,
    make: impl FnOnce(&World, Rc<RefCell<Vec<Value>>>) -> Box<dyn IToolBase>,
) -> Value {
    let world = Rc::new(build(get(case, "world").unwrap()));
    world.home(&[]);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let tool = make(&world, Rc::clone(&calls));
    let input = record_of(get(case, "input").unwrap());
    let read_only = flag(case, "readOnly");
    let result = {
        let world = Rc::clone(&world);
        block(async move { outcome(&world, tool.as_ref(), input, read_only).await })
    };
    let calls = a(calls.borrow().clone());
    object([
        ("result", result),
        ("calls", world.masked_value(&calls)),
        ("tree", world.files(&|t| world.masked(t))),
    ])
}

/// Calls started together: what each answered, the order in which they reached the runner and
/// ended, and the files they left.
fn overlap_case(case: &Value) -> Value {
    let world = Rc::new(build(get(case, "world").unwrap()));
    world.home(&[(
        "STRADA_UNITY_CLI".to_owned(),
        format!("{}/unity", world.root),
    )]);
    let log = Rc::new(RefCell::new(Vec::new()));
    let lift = get(case, "lift").unwrap().clone();
    let calls = items(get(case, "calls").unwrap()).to_vec();
    let results = {
        let (world, log) = (Rc::clone(&world), Rc::clone(&log));
        block(async move {
            let running: Vec<_> = calls
                .iter()
                .enumerate()
                .map(|(i, call)| {
                    let tool: Box<dyn IToolBase> = match str_of(&items(call)[0]).as_str() {
                        "mesh" => Box::new(mesh_tool(lift.clone(), Rc::clone(&log))),
                        "audio" => Box::new(AudioGenerateTool),
                        "bind" => Box::new(BindSpriteTool),
                        "place" => Box::new(PlacePrefabTool),
                        _ => Box::new(PrerenderFramesTool::default()),
                    };
                    let input = record_of(&items(call)[1]);
                    let (world, log) = (Rc::clone(&world), Rc::clone(&log));
                    start(async move {
                        let result = outcome(&world, tool.as_ref(), input, false).await;
                        log.borrow_mut().push(a([s("done"), n(i as f64)]));
                        result
                    })
                })
                .collect();
            let mut results = Vec::new();
            for one in running {
                results.push(one.await);
            }
            a(results)
        })
    };
    let log = a(log.borrow().clone());
    object([
        ("results", results),
        ("log", world.masked_value(&log)),
        ("tree", world.files(&|t| world.masked(t))),
    ])
}

// ---- the local runner stand-in ---------------------------------------------------------------------
struct Lift {
    script: Value,
    calls: Rc<RefCell<Vec<Value>>>,
}

fn kind_name(kind: LocalModelKind) -> &'static str {
    match kind {
        LocalModelKind::TextToImage => "text-to-image",
        LocalModelKind::ImageTo3d => "image-to-3d",
    }
}

fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    start(async move { value })
}

impl LocalRunnerLike for Lift {
    fn is_model_installed(&self, _id: &str) -> bool {
        flag(&self.script, "installed")
    }

    fn text_to_image(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out_path: String,
        options: ImageOptions,
    ) -> Task<Result<Drew, RunnerError>> {
        self.calls.borrow_mut().push(a([
            s("t2i"),
            s(&spec.id),
            js(&prompt),
            s(&out_path),
            options.negative.as_ref().map_or(Value::Null, js),
            options.size.map_or(Value::Null, n),
            options.remove_background.map_or(Value::Null, b),
        ]));
        let drawn = !matches!(get(&self.script, "draw"), Some(Value::Bool(false)));
        if drawn {
            std::fs::write(&out_path, "concept").unwrap();
        }
        ready(Ok(Drew {
            ok: drawn,
            detail: JsString::from(if drawn { "ok" } else { "no memory" }),
        }))
    }

    fn image_to_mesh(
        &self,
        spec: LocalModelSpec,
        image_path: String,
        out_path: String,
    ) -> Task<Result<Drew, RunnerError>> {
        self.calls
            .borrow_mut()
            .push(a([s("i2m"), s(&spec.id), s(&image_path), s(&out_path)]));
        if let Some(mesh) = opt_text(&self.script, "mesh") {
            std::fs::write(&out_path, mesh).unwrap();
        }
        let ok = !matches!(get(&self.script, "meshOk"), Some(Value::Bool(false)));
        ready(Ok(Drew {
            ok,
            detail: JsString::from(
                if ok {
                    "ok".to_owned()
                } else {
                    "out of memory ".repeat(20)
                }
                .as_str(),
            ),
        }))
    }

    fn text_to_image_batch(
        &self,
        _spec: &LocalModelSpec,
        _jobs: &[BatchJob],
        _options: &ImageOptions,
    ) -> Option<Task<Result<BatchOutcome, RunnerError>>> {
        None
    }
}

fn mesh_tool(script: Value, calls: Rc<RefCell<Vec<Value>>>) -> MeshGenerateTool {
    let available = flag(&script, "available");
    let installed = flag(&script, "installed");
    let seen = Rc::clone(&calls);
    let asked = Rc::clone(&calls);
    let spec_for: SpecFor = Rc::new(move |kind, id| {
        asked.borrow_mut().push(a([
            s("specFor"),
            s(kind_name(kind)),
            id.map_or(Value::Null, s),
        ]));
        installed.then(|| {
            get_model_spec(match kind {
                LocalModelKind::ImageTo3d => "triposr",
                LocalModelKind::TextToImage => "sd15",
            })
            .unwrap()
            .clone()
        })
    });
    MeshGenerateTool::new(GeneratorOptions {
        local_available: Rc::new(move |kind| {
            seen.borrow_mut()
                .push(a([s("available"), s(kind_name(kind))]));
            available
        }),
        runner: Some(Rc::new(Lift { script, calls })),
        spec_for: Some(spec_for),
        device: None,
    })
}

// ---- fetch -----------------------------------------------------------------------------------------
struct Chunk(RefCell<Option<Vec<u8>>>);

impl BodyStream for Chunk {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        ready(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        ready(Ok(()))
    }
}

struct Replies {
    replies: Value,
    at: RefCell<HashMap<String, usize>>,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl Fetch for Replies {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let headers = if init.headers.is_empty() {
            Value::Null
        } else {
            let mut o = Object::new();
            for (key, value) in &init.headers {
                o.insert(key.as_str(), s(value));
            }
            Value::Object(o)
        };
        let body = match &init.body {
            Some(FetchBody::Text(text)) => s(text),
            _ => Value::Null,
        };
        self.calls.borrow_mut().push(a([
            s(url),
            init.method.as_deref().map_or(Value::Null, s),
            headers,
            body,
        ]));
        let found = record_of(&self.replies)
            .iter()
            .find(|(key, _)| url.contains(&key.to_string_lossy()))
            .map(|(key, list)| (key.to_string_lossy(), list.clone()));
        let Some((key, list)) = found else {
            return ready(Err(Thrown::type_error("fetch failed")));
        };
        let mut at = self.at.borrow_mut();
        let count = at.entry(key).or_default();
        *count += 1;
        let reply = &items(&list)[(*count).min(items(&list).len()) - 1];
        let status = num(&items(reply)[0]);
        let body = str_of(&items(reply)[1]).into_bytes();
        ready(Ok(Response::new(
            status,
            Headers::default(),
            Some(Rc::new(Chunk(RefCell::new(Some(body))))),
        )))
    }
}

fn replies(script: Value, calls: &Rc<RefCell<Vec<Value>>>) -> Rc<dyn Fetch> {
    Rc::new(Replies {
        replies: script,
        at: RefCell::default(),
        calls: Rc::clone(calls),
    })
}

const HOME_LINK: &str = ".strada/unity-asset-store.json";

fn link_of(world: &World) -> UnityAssetStoreLink {
    let text = std::fs::read_to_string(format!("{}/{HOME_LINK}", world.root)).unwrap();
    UnityAssetStoreLink::from_object(record_of(&json::parse(&text).unwrap()))
}

// ---- Unity Link ------------------------------------------------------------------------------------
fn link_case(case: &Value) -> Value {
    let world = Rc::new(build(get(case, "world").unwrap()));
    let script = get(case, "script").unwrap().clone();
    let opts = get(case, "opts").unwrap();
    let env: Vec<(String, String)> = get(&script, "env").map_or_else(Vec::new, |env| {
        record_of(env)
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), str_of(v).replace("$T", &world.root)))
            .collect()
    });
    world.home(&env);
    let path = |key: &str| opt_text(opts, key).map(|v| v.replace("$T", &world.root));
    let calls = Rc::new(RefCell::new(Vec::new()));

    let spawned = Rc::clone(&calls);
    let how = opt_text(&script, "spawn");
    let spawn: SpawnImpl = Rc::new(move |bin, args, options, done| {
        spawned.borrow_mut().push(a([
            s("spawn"),
            s(bin),
            a(args.iter().map(|arg| s(arg))),
            n(options.timeout),
        ]));
        let error = match how.as_deref() {
            Some("throws") => {
                return Err(sb_proc::host::ProcError::InvalidArgValue(
                    "spawn EMFILE".to_owned(),
                ));
            }
            Some("enoent") => Some(ExecError {
                message: format!("spawn {bin} ENOENT"),
                code: ErrorCode::Name("ENOENT".to_owned()),
                killed: false,
            }),
            Some("exit") => Some(ExecError {
                message: "Command failed".to_owned(),
                code: ErrorCode::Exit(2),
                killed: false,
            }),
            _ => None,
        };
        drop(start(async move {
            sb_rt::set_immediate().await;
            done(error);
        }));
        Ok(())
    });

    let waited = Rc::clone(&calls);
    let plan = script.clone();
    let wait = Rc::new(move |output: &str, timeout_ms: f64| {
        waited
            .borrow_mut()
            .push(a([s("wait"), s(output), n(timeout_ms)]));
        if let Some(log) = opt_text(&plan, "log") {
            let dir = Path::new(output).parent().unwrap();
            std::fs::write(dir.join("editor.log"), log).unwrap();
        }
        if let Some(code) = opt_text(&plan, "code") {
            std::fs::write(output, code).unwrap();
        }
        ready(Ok(!matches!(get(&plan, "got"), Some(Value::Bool(false)))))
    });

    let token = get(&script, "token")
        .cloned()
        .unwrap_or_else(|| a([n(200.0), s(r#"{"refresh_token":"rt-fresh-1234567"}"#)]));
    let fetch = replies(object([("oauth2/token", a([token]))]), &calls);
    let hub = (!matches!(get(&script, "hub"), Some(Value::Bool(false)))).then(|| {
        Rc::new(|| {
            Some(HubCloudConfig {
                identity_host: "https://id.test".into(),
                packages_host: "https://pkg.test".into(),
                client_secret: "hub".into(),
            })
        }) as Rc<dyn Fn() -> Option<HubCloudConfig>>
    });
    let options = UnityLinkRunnerOptions {
        unity_bin: path("unityBin"),
        unity_cli: path("unityCli"),
        timeout_ms: get(opts, "timeoutMs").map(num),
        scratch_dir: path("scratchDir"),
        spawn: Some(spawn),
        wait_for_output: Some(wait),
        link_store_path: path("linkStorePath"),
        hub_cloud_config: hub,
        editors_dir: path("editorsDir"),
        fetch: Some(fetch),
    };
    let result = block(async move { Rc::new(run_unity_link(options).await) });
    let result = result.as_ref().as_ref().unwrap();
    let mut out = Object::new();
    out.insert("ok", b(result.ok));
    out.insert("detail", js(&result.detail));
    if let Some(file) = &result.link_file {
        out.insert("linkFile", s(file));
    }
    let calls = a(calls.borrow().clone());
    let linked = |t: &str| {
        replaced(&world.masked(t), r#""linkedAt": \d+"#, |_| {
            "\"linkedAt\": <now>".to_owned()
        })
    };
    object([
        ("result", world.masked_value(&Value::Object(out))),
        ("calls", world.masked_value(&calls)),
        ("tree", world.files(&linked)),
    ])
}

// ---- the cases -------------------------------------------------------------------------------------
fn run(case: &Case) -> Outcome {
    let input = decoded(&case.input);
    let answer = |value: Value| Outcome::Ok(value);
    match case.op.as_str() {
        "cli" => {
            let env: Vec<(String, String)> = record_of(get(&input, "env").unwrap())
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), str_of(v)))
                .collect();
            answer(s(&resolve_unity_cli_path_in(&env, &text(&input, "home"))))
        }
        "mesh" => {
            let script = get(&input, "lift").unwrap().clone();
            answer(tool_case(&input, |_, calls| {
                Box::new(mesh_tool(script, calls))
            }))
        }
        "audio" => answer(tool_case(&input, |_, _| Box::new(AudioGenerateTool))),
        "overlap" => answer(overlap_case(&input)),
        "bind" => answer(tool_case(&input, |_, _| Box::new(BindSpriteTool))),
        "place" => answer(tool_case(&input, |_, _| Box::new(PlacePrefabTool))),
        "delivery" => answer(tool_case(&input, |_, _| Box::new(UnityDeliveryMeasureTool))),
        "assets-unlinked" => answer(tool_case(&input, |_, _| {
            Box::new(MyAssetsCloudTool::default())
        })),
        "assets" => {
            let script = get(&input, "replies").unwrap().clone();
            let cached: Vec<JsString> = items(get(&input, "cached").unwrap())
                .iter()
                .map(|v| JsString::from(str_of(v).as_str()))
                .collect();
            answer(tool_case(&input, |world, calls| {
                let client = UnityAssetStoreClient::new(link_of(world), replies(script, &calls));
                let cache = format!("{}/cache", world.root);
                Box::new(MyAssetsCloudTool::new(
                    Some(Rc::new(move || Ok(Rc::clone(&client)))),
                    Some(Rc::new(move || cached.clone())),
                    Some(Rc::new(move || cache.clone())),
                ))
            }))
        }
        "load" => {
            let world = build(get(&input, "world").unwrap());
            world.home(&[]);
            match create_unity_asset_store_client(Some(replies(
                Value::Null,
                &Rc::new(RefCell::default()),
            ))) {
                Ok(_) => answer(b(true)),
                Err(error) => Outcome::error(error.name, error.message),
            }
        }
        "rotate" => {
            let world = build(get(&input, "world").unwrap());
            world.home(&[]);
            let calls = Rc::new(RefCell::new(Vec::new()));
            let token = format!(
                r#"{{"access_token":"at","refresh_token":"{}","expires_in":1}}"#,
                text(&input, "rotated")
            );
            let script = object([
                ("oauth2/token", a([a([n(200.0), s(&token)])])),
                ("purchases", a([a([n(200.0), s("[]")])])),
            ]);
            let client =
                UnityAssetStoreClient::with_sync(link_of(&world), replies(script, &calls), true);
            block(async move {
                let other = Rc::clone(&client);
                let first = start(async move { Rc::new(client.list_purchases(50.0, 0.0).await) });
                let second = start(async move { Rc::new(other.list_purchases(1.0, 1.0).await) });
                first.await.as_ref().as_ref().unwrap();
                second.await.as_ref().as_ref().unwrap();
            });
            let calls = a(calls.borrow().clone());
            answer(object([
                ("calls", calls),
                ("tree", world.files(&|t| world.masked(t))),
            ]))
        }
        "mark" => {
            let purchases: Vec<PurchasedPackage> = items(get(&input, "purchases").unwrap())
                .iter()
                .map(|title| PurchasedPackage {
                    product_id: "1".into(),
                    title: str_of(title).as_str().into(),
                    publisher: None,
                    downloaded_locally: false,
                })
                .collect();
            let cached: Vec<JsString> = items(get(&input, "cached").unwrap())
                .iter()
                .map(|v| str_of(v).as_str().into())
                .collect();
            answer(a(mark_downloaded(&purchases, &cached)
                .iter()
                .map(|p| b(p.downloaded_locally))))
        }
        "link" => answer(link_case(&input)),
        "editors" => {
            let world = build(get(&input, "world").unwrap());
            world.home(&[]);
            let dir = format!("{}/e", world.root);
            answer(a([
                a(installed_editor_versions(Some(&dir)).iter().map(|v| s(v))),
                editor_version(Some(&dir)).map_or(Value::Null, |v| s(&v)),
            ]))
        }
        "yaml" => {
            let value = text(&input, "text");
            let units: Vec<u16> = value.encode_utf16().collect();
            answer(a([
                js(&yaml_scalar(&units)),
                js(&yaml_string(&value.as_str().into()).unwrap()),
            ]))
        }
        "table" => {
            let units: Vec<u16> = text(&input, "text").encode_utf16().collect();
            answer(a(sprite_name_table(&units).unwrap().iter().map(|e| {
                object([("fileId", s(&e.file_id)), ("name", js(&e.name))])
            })))
        }
        "style" => style_case(
            &input,
            matches!(&case.expect, Outcome::Ok(v) if get(v, "whole").is_some()),
        ),
        "prerender" => answer(prerender_case(&input)),
        other => panic!("unknown op {other}"),
    }
}

fn style_case(input: &Value, whole: bool) -> Outcome {
    let given = record_of(get(input, "input").unwrap());
    let number = |key: &str| match given.get(key) {
        Some(Value::Number(n)) => *n,
        _ => f64::NAN,
    };
    let value = |key: &str| {
        given
            .get(key)
            .filter(|v| !matches!(v, Value::Undefined))
            .cloned()
    };
    let explicit = StyleInput {
        outline_width: number("outlineWidth"),
        width_scale: number("widthScale"),
        head_scale: number("headScale"),
        body_color: value("bodyColor"),
        outline_color: value("outlineColor"),
    };
    let profile = get(input, "profile").unwrap();
    let words = |key: &str| get(profile, key).map(|v| JsString::from(str_of(v).as_str()));
    let defaults = StyleDefaults {
        body_color: words("bodyColor"),
        outline_width: get(profile, "outlineWidth").map(num),
        outline_color: words("outlineColor"),
        width_scale: get(profile, "widthScale").map(num),
        head_scale: get(profile, "headScale").map(num),
        shading: words("shading"),
    };
    let style = resolve_prerender_style(&explicit, &defaults).unwrap();
    let script = build_render_script(&style).unwrap();
    let digest = Sha256::digest(script.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
    let mut out = vec![
        (
            "style",
            object([
                ("bodyColor", js(&style.body_color)),
                ("outlineWidth", n(style.outline_width)),
                ("widthScale", a(style.width_scale.map(n))),
                ("outlineColor", js(&style.outline_color)),
                ("headScale", n(style.head_scale)),
                ("shading", js(&style.shading)),
            ]),
        ),
        ("script", s(&digest)),
    ];
    // One case keeps the script whole.
    if whole {
        out.push(("whole", s(&script)));
    }
    Outcome::Ok(Value::Object(out.into_iter().collect()))
}

fn prerender_case(case: &Value) -> Value {
    let world = Rc::new(build(get(case, "world").unwrap()));
    let editor = format!("{}/unity", world.root);
    let holds_editor = std::fs::read(&editor).is_ok_and(|bytes| bytes.starts_with(b"#!"));
    if holds_editor {
        sb_log::node_fs::set_mode(&editor, 0o755).unwrap();
    }
    world.home(&[(
        "STRADA_UNITY_CLI".to_owned(),
        text(case, "cli").replace("$T", &world.root),
    )]);
    let reaped = format!("{}/pkill.log", world.root);
    let exec: SpawnImpl = Rc::new(move |file, args, options, done| {
        if file == "pkill" {
            std::fs::write(&reaped, format!("{}\n", args.join(" "))).unwrap();
            return Ok(());
        }
        exec_file(
            &SystemHost::default(),
            file,
            args,
            options,
            move |error, _, _| done(error),
        )
    });
    let input = record_of(get(case, "input").unwrap());
    let read_only = flag(case, "readOnly");
    let result = {
        let world = Rc::clone(&world);
        block(async move {
            outcome(
                &world,
                &PrerenderFramesTool::with_exec(exec),
                input,
                read_only,
            )
            .await
        })
    };
    object([
        ("result", result),
        ("tree", world.files(&|t| world.masked(t))),
    ])
}

#[test]
fn recorded_cases_replay() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("log.txt")).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-unity/W7-UNI3");
    let mut files = vec![dir.join("cases.json")];
    if sb_replay::exists(dir.join("heldout.json")) {
        files.push(dir.join("heldout.json"));
    }
    files.extend(std::env::var_os("SB_HELD_OUT").map(Into::into));
    for file in files {
        let mut cases = sb_replay::load_here(&file).unwrap();
        // Left out on Windows, not run: the recorded editor of `prerender` is a `#!/bin/sh`
        // stand-in.
        cases.retain(|case| !(cfg!(windows) && case.op == "prerender"));
        // And two that are Windows' own: there `\` in a given path is a separator
        // (`path #74`), and the app home is under `AppData` (`home store #426`).
        cases.retain(|case| {
            !(cfg!(windows) && ["path #74", "home store #426"].contains(&case.name.as_str()))
        });
        assert!(!cases.is_empty(), "{}: no cases", file.display());
        let report = sb_replay::replay(&cases, |case| windows_paths::as_recorded(case, run(case)));
        assert!(report.failed == 0, "{}: {report}", file.display());
    }
}
