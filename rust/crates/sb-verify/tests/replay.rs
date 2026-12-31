//! Cases recorded from the original (`fixtures/sb-verify/W4-VER1/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `SB_HELD_OUT` names one more.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir, object, to_number};
use sb_rt::Owned;
use sb_verify::agents::autonomy::art_direction::*;
use sb_verify::agents::autonomy::asset_provenance::*;
use sb_verify::agents::autonomy::batch_write_gate::*;
use sb_verify::agents::autonomy::built_as_specified::*;
use sb_verify::agents::autonomy::gdd_dimensionality::*;
use sb_verify::agents::autonomy::gdd_media::*;
use sb_verify::agents::autonomy::project_inventory::*;
use sb_verify::agents::autonomy::project_shell_allowlist::*;
use sb_verify::agents::autonomy::spec_scope::*;
use sb_verify::agents::write_judge::*;
use sb_verify::unity::project_fs::{Matcher, SceneWiringIo};
use sb_verify::unity::rules::{bypass::*, services::*, view_layer::*, wiring::*};

static NULL: Value = Value::Null;

// ---- values ----------------------------------------------------------------------------------------
fn s(v: &str) -> Value {
    Value::from(v)
}
fn n(v: usize) -> Value {
    Value::from(f64::from(u32::try_from(v).unwrap()))
}
fn f(v: f64) -> Value {
    sb_replay::number(v)
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn arr<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}
fn strings(items: &[String]) -> Value {
    arr(items, |i| s(i))
}
fn opt<T>(v: Option<T>, each: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Null, each)
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}
fn maybe_text(v: &Value) -> Option<String> {
    v.as_str().map(JsString::to_string_lossy)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn texts(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn usize_of(v: &Value) -> usize {
    to_number(v) as usize
}
fn bytes_of(v: &Value) -> Vec<u8> {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut bits, mut have) = (0_u32, 0_u32);
    for c in text(v).bytes().filter(|&c| c != b'=') {
        bits = (bits << 6) | u32::try_from(TABLE.iter().position(|&t| t == c).unwrap()).unwrap();
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}
fn record(properties: Vec<(&str, Value)>) -> Value {
    let properties = properties.into_iter();
    Value::Object(properties.map(|(k, v)| (JsString::from(k), v)).collect())
}
fn b64(bytes: &[u8]) -> Value {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut word = [0_u8; 3];
        word[..chunk.len()].copy_from_slice(chunk);
        let v = u32::from_be_bytes([0, word[0], word[1], word[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(v >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    s(&out)
}

// ---- results ---------------------------------------------------------------------------------------
fn batch(parse: BatchParse) -> Value {
    match parse {
        BatchParse::Ok { operations } => object([
            ("kind", s("ok")),
            (
                "operations",
                arr(&operations, |o| {
                    object([
                        ("tool", s(&o.tool)),
                        ("input", Value::Object(o.input.clone())),
                    ])
                }),
            ),
        ]),
        BatchParse::Unreviewable { reason } => {
            object([("kind", s("unreviewable")), ("reason", s(&reason))])
        }
    }
}
fn clip(m: &AudioClipMeasure) -> Value {
    let mut o = Object::default();
    if let Some(hash) = &m.hash {
        o.insert("hash", s(hash));
    }
    if let Some(seconds) = m.seconds {
        o.insert("seconds", f(seconds));
    }
    if let Some(kind) = m.synthesis {
        o.insert("synthesis", s(kind.as_str()));
    }
    Value::Object(o)
}
fn media(m: &MediaDisclosure) -> Value {
    let mut o = Object::default();
    o.insert(
        "signals",
        arr(&m.signals, |g| {
            object([
                ("kind", s(g.kind.as_str())),
                ("count", n(g.count)),
                ("excerpts", arr(&g.excerpts, js)),
            ])
        }),
    );
    o.insert("lines", arr(&m.lines, js));
    if let Some(refusal) = &m.refusal {
        o.insert("refusal", s(refusal));
    }
    Value::Object(o)
}
fn dimension(d: &DimensionalityDisclosure) -> Value {
    object([
        ("asksFor3D", Value::from(d.asks_for_3d)),
        (
            "signals",
            arr(&d.signals, |g| {
                object([
                    ("term", s(g.term)),
                    ("count", n(g.count)),
                    ("excerpts", arr(&g.excerpts, js)),
                ])
            }),
        ),
        ("lines", arr(&d.lines, js)),
    ])
}
fn coverage(r: &SpecCoverageReport) -> Value {
    let mut o = Object::default();
    o.insert("scheduled", n(r.scheduled));
    o.insert(
        "missing",
        arr(&r.missing, |e| {
            object([("unlock", s(&e.unlock)), ("name", s(&e.name))])
        }),
    );
    o.insert("gddPath", opt(r.gdd_path.as_deref(), s));
    for (key, set) in [
        ("scheduleUnreadable", r.schedule_unreadable),
        ("schedulePartial", r.schedule_partial),
        ("corpusPartial", r.corpus_partial),
    ] {
        if set {
            o.insert(key, Value::from(true));
        }
    }
    Value::Object(o)
}
fn finding(v: &Finding) -> Value {
    object([
        ("kind", s(v.kind.as_str())),
        ("reason", s(&v.reason)),
        ("paths", strings(&v.paths)),
    ])
}
fn size(t: TrustSize) -> Value {
    object([("files", n(t.files)), ("deleted", n(t.deleted))])
}
fn judged(j: &Judged) -> Value {
    object([
        ("findings", arr(&j.findings, finding)),
        ("changed", strings(&j.changed)),
        ("deleted", strings(&j.deleted)),
        ("created", strings(&j.created)),
        (
            "owned",
            arr(&j.owned, |t| {
                object([("path", s(&t.path)), ("file", s(&t.file))])
            }),
        ),
        ("totals", size(j.totals)),
    ])
}
fn kind_of(name: &str) -> FindingKind {
    match TrustKind::parse(name) {
        Some(kind) => FindingKind::Trust(kind),
        None => [
            FindingKind::Push,
            FindingKind::History,
            FindingKind::Outward,
            FindingKind::DirectoryDelete,
            FindingKind::OutsideProject,
            FindingKind::Unrecognised,
        ]
        .into_iter()
        .find(|k| k.as_str() == name)
        .unwrap(),
    }
}
fn judged_in(v: &Value) -> Judged {
    Judged {
        findings: list(field(v, "findings"))
            .iter()
            .map(|g| Finding {
                kind: kind_of(&text(field(g, "kind"))),
                reason: text(field(g, "reason")),
                paths: texts(field(g, "paths")),
            })
            .collect(),
        changed: texts(field(v, "changed")),
        deleted: texts(field(v, "deleted")),
        created: texts(field(v, "created")),
        owned: Vec::new(),
        totals: TrustSize {
            files: usize_of(field(field(v, "totals"), "files")),
            deleted: usize_of(field(field(v, "totals"), "deleted")),
        },
    }
}
fn ledger_in(v: &Value) -> Ledger {
    let pairs = |key: &str| field(v, key).as_object().unwrap().iter();
    Ledger {
        changed: texts(field(v, "changed")),
        deleted: texts(field(v, "deleted")),
        created: texts(field(v, "created")),
        own: pairs("own")
            .map(|(k, v)| (k.to_string_lossy(), text(v)))
            .collect(),
        windows: usize_of(field(v, "windows")),
        trusted: pairs("trusted")
            .map(|(k, v)| (TrustKind::parse(&k.to_string_lossy()).unwrap(), usize_of(v)))
            .collect(),
    }
}

// ---- worlds ----------------------------------------------------------------------------------------
#[derive(Default)]
struct LogIo {
    log: RefCell<Vec<Value>>,
    /// Reads of a path holding this throw.
    bad: Option<String>,
}
impl LogIo {
    fn note(&self, call: &str, path: &str) {
        self.log
            .borrow_mut()
            .push(Value::Array(vec![s(call), s(path)]));
    }
}
impl SceneWiringIo for LogIo {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.note("list", dir);
        DefaultBuiltAsSpecifiedIo.list_files(dir, matches)
    }
    fn read_file(&self, path: &str) -> std::io::Result<String> {
        self.note("read", path);
        // The recorded fragment is `/`-separated; a Windows path is not.
        let shown = if cfg!(windows) {
            path.replace('\\', "/")
        } else {
            path.to_owned()
        };
        if self.bad.as_deref().is_some_and(|bad| shown.contains(bad)) {
            return Err(std::io::Error::other("unreadable"));
        }
        DefaultBuiltAsSpecifiedIo.read_file(path)
    }
    fn exists(&self, path: &str) -> bool {
        self.note("exists", path);
        DefaultBuiltAsSpecifiedIo.exists(path)
    }
}
impl BuiltAsSpecifiedIo for LogIo {}

fn options(v: &Value) -> AssessOptions {
    AssessOptions {
        walk_budget: v.get("walkBudget").map(usize_of),
        art_direction: v.get("artDirection").map(text),
        runtime: v.get("runtime").map(|r| {
            let of = |key| to_number(field(r, key));
            RuntimeSceneEvidence {
                world_renderers: of("worldRenderers"),
                sprite_renderers: of("spriteRenderers"),
                mesh_renderers: of("meshRenderers"),
                sprites: texts(field(r, "sprites")),
                meshes: texts(field(r, "meshes")),
                primitive_meshes: of("primitiveMeshes"),
                audio_sources: of("audioSources"),
                audio_playing: of("audioPlaying"),
            }
        }),
    }
}

/// A scene as the original builds it, in its key order.
fn scene_json(r: &SceneStructure) -> Value {
    let head = [
        ("scene", Value::from(r.scene.as_str())),
        ("missing", Value::from(r.missing)),
        ("scaffolding", Value::from(r.scaffolding)),
        ("renderersInScene", n(r.renderers_in_scene)),
        ("renderersInPlacedPrefabs", n(r.renderers_in_placed_prefabs)),
        ("worldRenderersShipped", n(r.world_renderers_shipped)),
        (
            "renderersInReferencedPrefabs",
            n(r.renderers_in_referenced_prefabs),
        ),
        ("meshRenderers", n(r.mesh_renderers)),
        ("spriteRenderers", n(r.sprite_renderers)),
    ];
    let resolved = ("resolvedArtRefs", n(r.resolved_art_refs));
    let video = ("videoClipsBound", strings(&r.video_clips_bound));
    let refs = [
        ("projectRefs", n(r.project_refs)),
        ("builtInRefs", n(r.built_in_refs)),
        ("builtInIds", strings(&r.built_in_ids)),
        ("modelsBound", strings(&r.models_bound)),
    ];
    let tail = [
        ("camerasOrthographic", n(r.cameras_orthographic)),
        ("camerasPerspective", n(r.cameras_perspective)),
        ("gameObjects", n(r.game_objects)),
        ("prefabInstances", n(r.prefab_instances)),
        ("scripts", strings(&r.scripts)),
        ("audioSources", n(r.audio_sources)),
        ("audioSourcesBound", n(r.audio_sources_bound)),
        ("animators", n(r.animators)),
        ("animatorsBound", n(r.animators_bound)),
        ("animations", n(r.animations)),
        ("particleSystems", n(r.particle_systems)),
    ];
    let mut properties: Vec<(&str, Value)> = head.into_iter().collect();
    let [project, built_in, ids, models] = refs;
    // The literal of a missing scene orders these differently.
    if r.missing {
        properties.extend([resolved, video, project, built_in, ids, models]);
    } else {
        properties.extend([project, resolved, built_in, ids, models, video]);
    }
    properties.extend(tail);
    record(properties)
}

/// The report likewise; a `refusal` of `undefined` is left out, as `JSON.stringify` leaves it.
fn report_json(r: &BuiltAsSpecifiedReport) -> Value {
    let scenes = |list: &[SceneStructure]| Value::Array(list.iter().map(scene_json).collect());
    let mut properties = vec![
        ("scenes", scenes(&r.scenes)),
        ("shippedScenes", scenes(&r.shipped_scenes)),
        ("shippedRenderers", n(r.shipped_renderers)),
        ("shippedWorldRenderers", n(r.shipped_world_renderers)),
        ("referencedOnlyRenderers", n(r.referenced_only_renderers)),
        ("shippedProjectRefs", n(r.shipped_project_refs)),
        ("shippedBuiltInRefs", n(r.shipped_built_in_refs)),
        ("shippedMeshRenderers", n(r.shipped_mesh_renderers)),
        ("shippedSpriteRenderers", n(r.shipped_sprite_renderers)),
        ("shippedAudioSources", n(r.shipped_audio_sources)),
        ("shippedAudioSourcesBound", n(r.shipped_audio_sources_bound)),
        ("shippedAnimators", n(r.shipped_animators)),
        ("shippedAnimatorsBound", n(r.shipped_animators_bound)),
        ("shippedAnimations", n(r.shipped_animations)),
        ("shippedParticleSystems", n(r.shipped_particle_systems)),
        ("reachableAudioClips", n(r.reachable_audio_clips)),
        ("animatorControllers", n(r.animator_controllers)),
        ("animationClips", n(r.animation_clips)),
        ("artInventory", r.art_inventory.to_json()),
        ("unboundPrefabs", strings(&r.unbound_prefabs)),
        ("unboundModels", strings(&r.unbound_models)),
        ("unboundSprites", strings(&r.unbound_sprites)),
        (
            "placeholderSpritePaths",
            strings(&r.placeholder_sprite_paths),
        ),
        ("boundPlaceholderSprites", n(r.bound_placeholder_sprites)),
        ("primitiveScripts", strings(&r.primitive_scripts)),
        ("primitiveCallSites", n(r.primitive_call_sites)),
        ("disclosures", strings(&r.disclosures)),
        ("measured", Value::from(r.measured)),
        ("incomplete", strings(&r.incomplete)),
    ];
    if let Some(refusal) = &r.refusal {
        properties.push(("refusal", Value::from(refusal.as_str())));
    }
    record(properties)
}

fn full(report: &BuiltAsSpecifiedReport, gdd: Option<&str>) -> Result<Value, sb_js::JsError> {
    Ok(object([
        ("report", report_json(report)),
        (
            "compositions",
            arr(&report.scenes, |scene| {
                s(&describe_scene_composition(scene))
            }),
        ),
        ("media", media(&describe_media(gdd, report)?)),
        (
            "dimension",
            dimension(&describe_dimensionality(gdd, report)?),
        ),
    ]))
}

fn build(root: &Path, steps: &[Value]) {
    let mut tick = 0;
    for step in steps {
        let step = list(step);
        let (op, a) = (text(&step[0]), &step[1..]);
        let mut put = |name: &str, body: &[u8]| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, body).unwrap();
            tick += 1;
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + tick);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        match op.as_str() {
            "file" => put(&text(&a[0]), text(&a[1]).as_bytes()),
            "b64" => put(&text(&a[0]), &bytes_of(&a[1])),
            "dir" => std::fs::create_dir_all(root.join(text(&a[0]))).unwrap(),
            "link" => {
                let link = root.join(text(&a[1]));
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                let target = text(&a[0]).replace("$T", root.to_str().unwrap());
                sb_log::node_fs::symlink(&target, link.to_str().unwrap()).unwrap();
            }
            _ => {
                let status = std::process::Command::new("git")
                    .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                    .args(["-c", "commit.gpgsign=false"])
                    .args(a.iter().map(text))
                    .current_dir(root)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success(), "git");
            }
        }
    }
}

fn substitute(v: &Value, from: &str, to: &str) -> Value {
    match v {
        Value::String(x) => s(&x.to_string_lossy().replace(from, to)),
        Value::Array(items) => arr(items, |i| substitute(i, from, to)),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), substitute(v, from, to)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `$T` back over the world's folder, in every text (ill-formed texts hold no path).
fn mask(v: &Value, root: &str) -> Value {
    match v {
        Value::String(x) if !x.to_string_lossy().contains(root) => v.clone(),
        Value::String(x) => {
            let shown = x.to_string_lossy().replace(root, "$T");
            // The original's `path.join` gives `\\` on Windows; the recording's is `/`.
            if cfg!(windows) {
                s(&shown.replace('\\', "/"))
            } else {
                s(&shown)
            }
        }
        Value::Array(items) => arr(items, |i| mask(i, root)),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), mask(v, root))).collect())
        }
        other => other.clone(),
    }
}

fn call(root: &str, op: &str, a: &[Value], io: &LogIo) -> Result<Value, sb_js::JsError> {
    let arg = |i: usize| a.get(i).unwrap_or(&NULL);
    let owned = root.to_owned();
    Ok(match op {
        "built" => full(
            &assess_built_as_specified(root, Some(io), &options(arg(0)))?,
            maybe_text(arg(1)).as_deref(),
        )?,
        "builtDefault" => full(
            &assess_built_as_specified(root, None, &options(arg(0)))?,
            maybe_text(arg(1)).as_deref(),
        )?,
        "builtAsync" => {
            let opts = options(arg(0));
            let report = sb_rt::run(assess_built_as_specified_async(owned, opts)).unwrap()?;
            full(&report, maybe_text(arg(1)).as_deref())?
        }
        "wiring" => {
            let r = assess_scene_wiring(root, Some(io))?;
            object([
                ("wired", Value::from(r.wired)),
                ("scenes", strings(&r.scenes)),
                ("configClasses", strings(&r.config_classes)),
                ("configAssets", strings(&r.config_assets)),
                (
                    "problems",
                    arr(&r.problems, |p| {
                        object([("kind", s(p.kind.as_str())), ("detail", s(&p.detail))])
                    }),
                ),
            ])
        }
        "view" => opt(assess_view_layer(root, Some(io))?, |v| {
            object([
                ("hasViews", Value::from(v.has_views)),
                ("prefabCount", n(v.prefab_count)),
                ("scriptCount", n(v.script_count)),
                ("camerslessScenes", strings(&v.camersless_scenes)),
            ])
        }),
        "services" => arr(&assess_unregistered_services(root, Some(io), None)?, |u| {
            object([("name", s(&u.name)), ("file", s(&u.file))])
        }),
        "bypass" => arr(&assess_framework_bypass(root, Some(io), None)?, |b| {
            object([
                ("what", s(&b.what)),
                ("count", n(b.count)),
                ("instead", s(&b.instead)),
            ])
        }),
        "inventory" => {
            let i = read_project_inventory(root, Some(io))?;
            let value = object([
                ("modules", strings(&i.modules)),
                ("services", strings(&i.services)),
                ("scenes", strings(&i.scenes)),
                ("shippedScenes", strings(&i.shipped_scenes)),
                ("scriptCount", n(i.script_count)),
                ("measured", Value::from(i.measured)),
            ]);
            let described = describe_project_inventory(root, Some(io))?;
            Value::Array(vec![value, opt(described.as_deref(), s)])
        }
        "findDoc" => opt(find_design_doc(root)?.as_deref(), s),
        "specScope" => {
            let doc = maybe_text(arg(0)).map(|d| d.replace("$T", root));
            coverage(&assess_spec_scope(root, doc.as_deref(), None, None)?)
        }
        "judge" => {
            let git_log = PathBuf::from(std::env::var(FAKE_GIT).unwrap()).join("log");
            std::fs::write(&git_log, "").unwrap();
            let a: Vec<Value> = a.iter().map(|v| substitute(v, "$T", root)).collect();
            let operations = list(&a[0])
                .iter()
                .map(|o| Operation {
                    tool: text(field(o, "tool")),
                    input: Value::Object(field(o, "input").as_object().unwrap().clone()),
                })
                .collect();
            let context = JudgeContext {
                root: text(field(&a[1], "root")),
                source_root: text(field(&a[1], "sourceRoot")),
            };
            let ledger = Owned::new(ledger_in(&a[2]));
            let (result, own) = sb_rt::run(async move {
                match sb_rt::start(judge_write(operations, context, ledger)).await {
                    Ok(result) => {
                        let own = sb_rt::start(owned_content(result.clone())).await;
                        (Ok(result), own)
                    }
                    Err(e) => (Err(e), Vec::new()),
                }
            })
            .unwrap();
            let own: Object = own
                .iter()
                .map(|(k, v)| (JsString::from(k.as_str()), s(v)))
                .collect();
            let calls = std::fs::read_to_string(&git_log).unwrap();
            io.log.borrow_mut().extend(calls.lines().map(s));
            Value::Array(vec![judged(&result?), Value::Object(own)])
        }
        other => panic!("call {other}"),
    })
}

fn world(input: &[Value]) -> Value {
    let dir = TempDir::new().unwrap();
    let root: PathBuf = sb_log::node_fs::canonicalize(dir.path()).unwrap();
    build(&root, list(&input[0]));
    let root = root.to_str().unwrap();
    let mut bad = None;
    let mut seen = Vec::new();
    for c in list(&input[1]) {
        let c = list(c);
        if text(&c[0]) == "fail" {
            bad = Some(text(&c[1]));
            continue;
        }
        let io = LogIo {
            bad: bad.clone(),
            ..LogIo::default()
        };
        let outcome = call(root, &text(&c[0]), &c[1..], &io);
        let log = Value::Array(io.log.borrow().clone());
        let value = match outcome {
            Ok(v) => object([("ok", v), ("log", log)]),
            Err(e) => object([
                (
                    "err",
                    Value::Array(vec![s(&format!("{:?}", e.kind)), s(&e.message)]),
                ),
                ("log", log),
            ]),
        };
        seen.push(mask(&value, root));
    }
    Value::Array(seen)
}

// ---- cases -----------------------------------------------------------------------------------------
fn run(case: &Case) -> Outcome {
    match answer(&case.op, list(&case.input)) {
        Ok(v) => Outcome::Ok(v),
        Err(e) => e.into(),
    }
}

fn answer(op: &str, a: &[Value]) -> Result<Value, sb_js::JsError> {
    let is_write = |t: &str| t.starts_with("file_") && t != "file_read";
    Ok(match op {
        "batch" => {
            let writes = a[1].as_bool().unwrap();
            let input = a[0].as_object().unwrap();
            batch(parse_batch_operations(
                input,
                writes.then_some(&is_write as &dyn Fn(&str) -> bool),
            ))
        }
        "chain" => {
            struct Judge;
            impl ChainJudge for Judge {
                fn is_write(&self, tool: &str) -> bool {
                    tool.starts_with("file_") && tool != "file_read"
                }
                fn dispatches(&self, tool: &str) -> bool {
                    tool == "batch_execute"
                }
            }
            let planned: Vec<PlannedOperation> = list(&a[0])
                .iter()
                .map(|p| PlannedOperation {
                    tool: text(field(p, "tool")),
                    input: field(p, "input").as_object().unwrap().clone(),
                    unresolved: texts(field(p, "unresolved")),
                })
                .collect();
            batch(parse_chain_operations(&planned, &Judge))
        }
        "allow" => {
            let found = match_project_scoped_allowlist(
                &text(&a[0]),
                maybe_text(&a[1]).as_deref(),
                maybe_text(&a[2]).as_deref(),
                &text(&a[3]),
            )?;
            opt(found, |m| object([("rule", s(m.rule))]))
        }
        "art" => {
            let t = text(&a[0]);
            Value::Array(vec![
                Value::from(asks_for_flat_art(&t)?),
                Value::from(asks_for_primitive_art(&t)?),
            ])
        }
        "mediaText" => {
            let t = text(&a[0]);
            Value::Array(vec![
                Value::from(denies_sound_anywhere(&t)?),
                Value::from(asks_for_sound_anywhere(&t)?),
                strings(&audio_cues_named(&t)?),
            ])
        }
        "yaml" => arr(&parse_unity_documents(&text(&a[0]))?, |d| {
            object([
                ("className", s(&d.class_name)),
                ("lines", strings(&d.lines)),
                ("fileId", opt(d.file_id.as_deref(), s)),
            ])
        }),
        "scaffold" => Value::from(is_scaffolding_scene(&text(&a[0]))?),
        "schedule" => {
            let t = text(&a[0]);
            let mut partial = false;
            let elements = extract_scheduled_elements(&t, Some(&mut partial))?;
            Value::Array(vec![
                arr(&elements, |e| {
                    object([("unlock", s(&e.unlock)), ("name", s(&e.name))])
                }),
                Value::from(partial),
                Value::from(schedule_looks_present(&t)?),
            ])
        }
        "scopeText" => {
            let corpus = text(&a[1]);
            let files = |_: &str| vec!["/nope/Assets/A.cs".to_owned()];
            let read = |_: &str| match corpus.as_str() {
                "" => Err(std::io::Error::other("unreadable")),
                _ => Ok(corpus.clone()),
            };
            coverage(&assess_spec_scope_of_text(
                "/nope",
                &text(&a[0]),
                None,
                Some(&files),
                Some(&read),
            )?)
        }
        "tokens" => strings(&element_code_tokens(&text(&a[0]))?),
        "png" => {
            let bytes = bytes_of(&a[0]);
            Value::Array(vec![
                opt(read_png_dimensions(&bytes), |d| {
                    object([("width", f(d.width.into())), ("height", f(d.height.into()))])
                }),
                opt(decode_png_rgba(&bytes), |d| {
                    object([
                        ("width", f(d.width.into())),
                        ("height", f(d.height.into())),
                        ("rgba", b64(&d.rgba)),
                    ])
                }),
                opt(measure_png_content(&bytes), |c| {
                    object([
                        ("colours", n(c.colours)),
                        ("edgeShare", f(c.edge_share)),
                        ("opaqueShare", f(c.opaque_share)),
                    ])
                }),
                Value::from(png_chunks_fit(&bytes)),
                s(classify_png_bytes(&bytes).as_str()),
            ])
        }
        "wav" => {
            let bytes = bytes_of(&a[0]);
            let kind = if text(&a[1]) == "music" {
                SynthesisKind::Music
            } else {
                SynthesisKind::Sfx
            };
            let marked = mark_synthesized_wav(&bytes, kind);
            Value::Array(vec![
                clip(&measure_audio_bytes(&bytes)),
                b64(&marked),
                clip(&measure_audio_bytes(&marked)),
            ])
        }
        "totals" => judged(&against_totals(judged_in(&a[0]), &ledger_in(&a[1]))),
        "rule" => {
            let yes = usize_of(&a[3]);
            let closed = maybe_text(&a[1]);
            let v = rule_on(
                &judged_in(&a[0]),
                closed.as_deref(),
                &ledger_in(&a[2]),
                |_| yes,
            );
            object([
                ("verdict", s(v.verdict.as_str())),
                ("reason", s(&v.reason)),
                ("byTrust", arr(&v.by_trust, finding)),
                ("asked", arr(&v.asked, finding)),
            ])
        }
        "world" => world(a),
        other => panic!("op {other}"),
    })
}

const FAKE_GIT: &str = "SB_VERIFY_FAKE_GIT";

/// The recording put a `git` on PATH that writes its calls down. PATH is the process's, so the test
/// runs itself again with the same stand-in in front of it.
fn with_fake_git() {
    let bin = TempDir::new().unwrap();
    let dir = sb_log::node_fs::canonicalize(bin.path()).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|d| d.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let script = dir.join("git");
    let body = format!(
        "#!/bin/sh\nprintf '%s|%s\\n' \"$(pwd -P)\" \"$*\" >> \"${{0%/*}}/log\"\nexec \"{}\" \"$@\"\n",
        real.display()
    );
    std::fs::write(&script, body).unwrap();
    sb_log::node_fs::set_mode(&script, 0o755).unwrap();
    let path =
        std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
            .unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["recorded_cases_replay", "--exact", "--nocapture"])
        .env("PATH", path)
        .env(FAKE_GIT, &dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn recorded_cases_replay() {
    // The stand-in for `git` is a `/bin/sh` script; Windows leaves out what needs it.
    if cfg!(unix) && std::env::var_os(FAKE_GIT).is_none() {
        return with_fake_git();
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-verify/W4-VER1");
    replay_file(&fixtures.join("cases.json"));
    replay_file(&fixtures.join("heldout.json"));
    if let Ok(more) = std::env::var("SB_HELD_OUT") {
        replay_file(Path::new(&more));
    }
}

fn replay_file(path: &Path) {
    let mut cases = sb_replay::load_here(path).unwrap();
    if cfg!(windows) {
        // These worlds hold `Docs/design.md` and are asked for `docs/design.md`, which a
        // Windows folder finds, for the original too.
        let found_in_any_case: &[&str] = if path.ends_with("cases.json") {
            &[
                "world-1", "world-11", "world-14", "world-20", "world-22", "world-25",
            ]
        } else {
            &["world-13", "world-17", "world-30"]
        };
        cases.retain(|case| {
            !asks_the_judge(case) && !found_in_any_case.contains(&case.name.as_str())
        });
    }
    assert!(!cases.is_empty(), "{}: no cases", path.display());
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{}: {report}", path.display());
}

/// Whether a world calls `judge`, whose `git` calls the recording wrote down.
fn asks_the_judge(case: &Case) -> bool {
    case.op == "world"
        && list(&list(&case.input)[1])
            .iter()
            .any(|call| text(&list(call)[0]) == "judge")
}
