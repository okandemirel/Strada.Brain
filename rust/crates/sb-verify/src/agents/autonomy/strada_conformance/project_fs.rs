//! What the guard reads of the project on disk, and the census it keeps of it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use sb_codeintel::agents::autonomy::csharp_source::{declares_cs_test, is_vendor_path};
use sb_js::dir::{DirEntry, Kind, read_dir_sorted};
use sb_js::json::{self, Value};
use sb_log::Meta;
use sb_log::logger::get_logger;

use crate::agents::autonomy::project_walk::{
    Matcher, READ_CONCURRENCY, ReplayOptions, ReplayResult, TreeSnapshot, cached_read_file,
    for_each_file_text, io, snapshot_tree,
};
use crate::text::{exists, join, read_utf8, resolve};
use crate::unity::project_fs::{SCENE_WALK_BUDGET, SCENE_WALK_VISIT_CAP, SceneWiringIo};

use super::{Error, SourceSize, StradaConformanceGuard};

/// The visit cap of every walk here, and of the snapshot `prepare` records.
pub(super) const CONFORMANCE_WALK_VISIT_CAP: usize = 60_000;
/// The budget of a walk that names none.
pub(super) const WALK_BUDGET: usize = 4000;
/// Walk limits of the `.asset` census: the budget counts `.asset` files.
pub(super) const ASSET_CENSUS_BUDGET: usize = 20_000;
const META_CENSUS_BUDGET: usize = 60_000;
/// How long a census stays good with no tool call in between.
const CENSUS_TTL_MS: f64 = 30_000.0;

/// Every file under a directory, links not followed, and whether the walk stopped before it saw
/// everything. With `matches` the budget counts matches.
pub(super) fn walk_files_with_status(
    dir: &str,
    budget: usize,
    matches: Option<&Matcher<'_>>,
) -> ReplayResult {
    // An empty snapshot reads every directory as it gets there.
    TreeSnapshot::default().replay(dir, matches, unfollowed(budget))
}

pub(super) fn unfollowed(budget: usize) -> ReplayOptions {
    ReplayOptions {
        budget,
        visit_cap: CONFORMANCE_WALK_VISIT_CAP,
        follow_links: false,
    }
}

pub(super) fn walk_files(dir: &str, budget: usize, matches: Option<&Matcher<'_>>) -> Vec<String> {
    walk_files_with_status(dir, budget, matches).files
}

/// `statSync(file).mtimeMs`.
fn mtime_ms(file: &str) -> Option<f64> {
    let modified = std::fs::metadata(file).ok()?.modified().ok()?;
    Some(match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs() as f64 * 1e3 + f64::from(after.subsec_nanos()) / 1e6,
        Err(before) => {
            let before = before.duration();
            -(before.as_secs() as f64 * 1e3 + f64::from(before.subsec_nanos()) / 1e6)
        }
    })
}

/// PNG frames under `recordings` written at or after `since_ms`: its own files, and every
/// subdirectory whose mtime says something was added since.
pub(super) fn frames_written_since(recordings: &str, since_ms: f64) -> Vec<String> {
    let fresh = |file: &str| mtime_ms(file).is_some_and(|at| at >= since_ms);
    let png = |file: &str| file.ends_with(".png");
    let mut out = Vec::new();
    let Ok(entries) = read_dir_sorted(recordings) else {
        return out;
    };
    for entry in entries {
        let full = join(&[recordings, &entry.name]);
        if entry.kind == Kind::Directory {
            // A device's screen is not a frame.
            if entry.name == "device-install" || !fresh(&full) {
                continue;
            }
            out.extend(
                walk_files(&full, 400, Some(&png))
                    .into_iter()
                    .filter(|f| fresh(f)),
            );
        } else if entry.name.ends_with(".png") && fresh(&full) {
            out.push(full);
        }
        if out.len() >= 400 {
            break;
        }
    }
    out
}

/// Every guid the `.asset` files under Assets name, and whether the walk saw them all.
pub(super) struct AssetGuidCensus {
    pub(super) guids: HashSet<String>,
    pub(super) truncated: bool,
}

pub(super) fn add_guid_tokens(text: &str, into: &mut HashSet<String>) -> Result<(), Error> {
    let token = re!(r"(?<![0-9a-f])[0-9a-f]{32}(?![0-9a-f])", "gu");
    into.extend(
        token
            .all(text)?
            .iter()
            .filter_map(|m| crate::re::group(m, 0)),
    );
    Ok(())
}

/// Which guids do the `.asset` files under Assets point at?
pub(super) fn asset_referenced_guids(assets_root: &str) -> Result<AssetGuidCensus, Error> {
    // Filtered inside the walk so the budget counts `.asset` files.
    let asset = |f: &str| f.ends_with(".asset");
    let walk = walk_files_with_status(assets_root, ASSET_CENSUS_BUDGET, Some(&asset));
    let mut guids = HashSet::new();
    for file in &walk.files {
        // Unreadable asset: cannot prove a reference.
        if let Ok(text) = read_utf8(file) {
            add_guid_tokens(&text, &mut guids)?;
        }
    }
    Ok(AssetGuidCensus {
        guids,
        truncated: walk.truncated,
    })
}

/// Every guid a `.meta` under these roots declares, and whether every `.meta` was read.
pub(super) struct KnownGuidCensus {
    pub(super) known: HashSet<String>,
    pub(super) complete: bool,
}

fn meta_guid(text: &str) -> Option<String> {
    re!(r"guid:\s*([a-f0-9]{32})", "u")
        .group(text)
        .ok()
        .flatten()
}

fn is_meta(f: &str) -> bool {
    f.ends_with(".meta")
}

pub(super) fn known_guid_census(bases: &[String]) -> KnownGuidCensus {
    let mut known = HashSet::new();
    let mut complete = true;
    for base in bases {
        if !exists(base) {
            continue;
        }
        // Filtered inside the walk so the budget counts `.meta` files.
        let walk = walk_files_with_status(base, META_CENSUS_BUDGET, Some(&is_meta));
        if walk.truncated {
            complete = false;
        }
        for file in &walk.files {
            // Unreadable meta: cannot learn its guid.
            if let Some(guid) = read_utf8(file).ok().and_then(|t| meta_guid(&t)) {
                known.insert(guid);
            }
        }
    }
    KnownGuidCensus { known, complete }
}

/// The same census, walked and read a call at a time (see `prepare`).
pub(super) async fn known_guid_census_async(
    bases: Vec<String>,
    assets: Rc<TreeSnapshot>,
) -> Rc<KnownGuidCensus> {
    let known = Rc::new(RefCell::new(HashSet::new()));
    let mut complete = true;
    for base in bases {
        let snapshot = if assets.root == base {
            assets.clone()
        } else {
            if io(std::fs::metadata(&base)).await.is_err() {
                continue;
            }
            Rc::new(sb_rt::start(snapshot_tree(base.clone(), CONFORMANCE_WALK_VISIT_CAP)).await)
        };
        let walk = snapshot.replay(&base, Some(&is_meta), unfollowed(META_CENSUS_BUDGET));
        if walk.truncated {
            complete = false;
        }
        let into = known.clone();
        sb_rt::start(for_each_file_text(
            walk.files,
            move |_, text| {
                if let Some(guid) = text.and_then(|t| meta_guid(&t)) {
                    into.borrow_mut().insert(guid);
                }
            },
            READ_CONCURRENCY,
        ))
        .await;
    }
    let known = known.take();
    Rc::new(KnownGuidCensus { known, complete })
}

/// Does `Packages/manifest.json` depend on a package Unity fetches into `Library/PackageCache`?
pub(super) fn manifest_names_registry_packages(project_path: &str) -> bool {
    let manifest = read_utf8(&join(&[project_path, "Packages", "manifest.json"]))
        .ok()
        .and_then(|text| json::parse(&text).ok());
    let Some(manifest) = manifest else {
        return false;
    };
    let registry = |spec: &Value| {
        spec.as_str()
            .is_some_and(|s| !s.to_string_lossy().starts_with("file:"))
    };
    match manifest.get("dependencies") {
        Some(Value::Object(deps)) => deps.iter().any(|(_, spec)| registry(spec)),
        Some(Value::Array(deps)) => deps.iter().any(registry),
        _ => false,
    }
}

pub(super) fn module_dir(project_path: &str, module_root: &str) -> String {
    resolve(&[project_path, module_root])
}

/// The assembly name Unity enforces: the `name` inside the `.asmdef`, else `fallback`.
pub(super) fn assembly_name_of(asmdef_path: &str, fallback: &str) -> String {
    read_utf8(asmdef_path)
        .ok()
        .and_then(|text| json::parse(&text).ok())
        .and_then(|parsed| {
            let name = parsed.get("name")?.as_str()?.to_string_lossy();
            let name = sb_js::trim(&name);
            (!name.is_empty()).then(|| name.to_owned())
        })
        .unwrap_or_else(|| fallback.to_owned())
}

/// `readdirSync(dir, { withFileTypes: true })` with Node's error.
fn read_dir(dir: &str) -> Result<Vec<DirEntry>, Error> {
    read_dir_sorted(dir)
        .map_err(|e| Error::Fs(format!("{}, scandir '{dir}'", sb_log::node_fs::reason(&e))))
}

fn under(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

pub(super) fn default_list_asmdefs(dir: &str) -> Result<Vec<String>, Error> {
    fn walk(current: &str, prefix: &str, depth: u32, found: &mut Vec<String>) -> Result<(), Error> {
        for entry in read_dir(current)? {
            let rel = under(prefix, &entry.name);
            if entry.kind == Kind::Directory {
                if depth > 0 {
                    walk(&join(&[current, &entry.name]), &rel, depth - 1, found)?;
                }
                continue;
            }
            if re!(r"\.asmdef$", "i").test(&entry.name)? {
                found.push(rel);
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    if exists(dir) {
        walk(dir, "", 4, &mut found)?;
    }
    Ok(found)
}

/// The contents of the C# sources under a test assembly's directory.
pub(super) fn default_test_sources(dir: &str) -> Result<Vec<String>, Error> {
    fn walk(root: &str, current: &str, depth: u32, sources: &mut Vec<String>) -> Result<(), Error> {
        let entries = read_dir(current)?;
        // A folder with its own .asmdef takes its sources out of the parent assembly.
        if current != root
            && entries
                .iter()
                .any(|e| e.kind == Kind::File && e.name.ends_with(".asmdef"))
        {
            return Ok(());
        }
        for entry in entries {
            let full = join(&[current, &entry.name]);
            if entry.kind == Kind::Directory {
                if depth > 0 {
                    walk(root, &full, depth - 1, sources)?;
                }
                continue;
            }
            if !entry.name.ends_with(".cs") {
                continue;
            }
            // Unreadable file: no evidence either way.
            if let Ok(source) = read_utf8(&full) {
                sources.push(source);
            }
        }
        Ok(())
    }
    let mut sources = Vec::new();
    if exists(dir) {
        walk(dir, dir, 3, &mut sources)?;
    }
    Ok(sources)
}

/// Anything under a Tests folder, or a file whose name says so.
pub fn is_test_source_path(path: &str) -> bool {
    re!(r"(?:^|[/\\])Tests~?[/\\]", "u")
        .test(path)
        .unwrap_or(false)
        || re!(r"(?:^|[/\\])\w*Tests?\.cs$", "u")
            .test(path)
            .unwrap_or(false)
}

pub(super) fn default_source_sizes(dir: &str) -> Result<Vec<SourceSize>, Error> {
    fn walk(
        current: &str,
        prefix: &str,
        depth: u32,
        sizes: &mut Vec<SourceSize>,
    ) -> Result<(), Error> {
        for entry in read_dir(current)? {
            let full = join(&[current, &entry.name]);
            let rel = under(prefix, &entry.name);
            if entry.kind == Kind::Directory {
                if depth > 0 {
                    walk(&full, &rel, depth - 1, sizes)?;
                }
                continue;
            }
            if !entry.name.ends_with(".cs") {
                continue;
            }
            // Unreadable file: no evidence either way.
            if let Ok(source) = read_utf8(&full) {
                sizes.push(SourceSize {
                    path: rel,
                    lines: source.split('\n').count(),
                });
            }
        }
        Ok(())
    }
    let mut sizes = Vec::new();
    if exists(dir) {
        walk(dir, "", 4, &mut sizes)?;
    }
    Ok(sizes)
}

/// Does this source declare a test NUnit will run?
pub(super) fn declares_test(source: &str) -> Result<bool, Error> {
    let units: Vec<u16> = source.encode_utf16().collect();
    Ok(declares_cs_test(&units)?)
}

/// The names of every file under a module. A missing directory reads as empty.
pub(super) fn default_list_dir(dir: &str) -> Result<Vec<String>, Error> {
    fn walk(current: &str, names: &mut Vec<String>) -> Result<(), Error> {
        for entry in read_dir(current)? {
            if entry.kind == Kind::Directory {
                walk(&join(&[current, &entry.name]), names)?;
                continue;
            }
            names.push(entry.name);
        }
        Ok(())
    }
    let mut names = Vec::new();
    if exists(dir) {
        walk(dir, &mut names)?;
    }
    Ok(names)
}

/// Files that carry art rather than behaviour.
const ART_SOURCE_EXT: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".tga", ".psd", ".bmp", ".gif", ".exr", ".fbx", ".obj", ".blend",
    ".dae", ".glb", ".gltf", ".wav", ".mp3", ".ogg", ".aiff",
];

/// Files that put something on screen.
const RENDERABLE_EXT: &[&str] = &[
    ".prefab", ".unity", ".mat", ".png", ".jpg", ".jpeg", ".tga", ".psd", ".bmp", ".gif", ".exr",
];

fn has_extension(file_path: &str, extensions: &[&str]) -> bool {
    file_path
        .rfind('.')
        .and_then(|dot| file_path.get(dot..))
        .is_some_and(|ext| extensions.contains(&sb_js::to_lower_case(ext).as_str()))
}

pub(super) fn is_art_source_file(file_path: &str) -> bool {
    has_extension(file_path, ART_SOURCE_EXT)
}

pub(super) fn is_renderable_file(file_path: &str) -> bool {
    has_extension(file_path, RENDERABLE_EXT)
}

/// The guid out of a Unity `.meta` file, or `None` when unreadable or missing.
pub(super) fn read_guid_from_meta(meta_path: &str) -> Option<String> {
    let text = read_utf8(meta_path).ok()?;
    re!(r"^guid:\s*([0-9a-f]{32})\s*$", "m")
        .group(&text)
        .ok()
        .flatten()
}

/// A diagnostic line that cannot be the reason something fails.
pub(super) fn debug_log<const N: usize>(message: &str, meta: [(&str, &str); N]) {
    // No logger, or a failed write: not worth an error.
    if let Ok(logger) = get_logger() {
        let _ = logger.debug(message, Some(meta.into_iter().collect::<Meta>()));
    }
}

/// Debug only: did any guard observe a project write this run?
pub(super) fn log_guard_write(tool_name: &str, file_path: &str) {
    debug_log(
        "Conformance guard saw a project write",
        [("toolName", tool_name), ("filePath", file_path)],
    );
}

pub(super) fn is_inside_assets(file_path: &str) -> bool {
    re!(r"(^|\/)Assets\/", "i")
        .test(&file_path.replace('\\', "/"))
        .unwrap_or(false)
}

/// Every module root named anywhere in a block of text.
pub(super) fn module_roots_in(text: &str) -> Result<Vec<String>, Error> {
    let mut roots: Vec<String> = Vec::new();
    if text.is_empty() {
        return Ok(roots);
    }
    let mut seen = HashSet::new();
    for line in re!(r"[\s,;]+", "u").split(text)? {
        if let Some(root) = module_root_for(&line)?
            && seen.insert(root.clone())
        {
            roots.push(root);
        }
    }
    Ok(roots)
}

/// `…/Modules/<Name>`, the layout `strada_create_module` produces; not a vendor's.
pub(super) fn module_root_for(file_path: &str) -> Result<Option<String>, Error> {
    let normalized = file_path.replace('\\', "/");
    if is_vendor_path(&normalized) {
        return Ok(None);
    }
    let found = re!(r"(^|\/)Modules\/([^/]+)\/", "i").exec(&normalized)?;
    Ok(found.and_then(|m| {
        let whole = crate::re::group(&m, 0)?;
        let end = m.index + sb_js::len16(&whole);
        let root = sb_js::slice16(&normalized, 0, Some(end as i64)).into_owned();
        Some(root.strip_suffix('/').map(str::to_owned).unwrap_or(root))
    }))
}

/// Which tree the rules read: where the writes go.
pub fn conformance_project_path<'a>(
    lease_path: Option<&'a str>,
    source_root: Option<&'a str>,
) -> Option<&'a str> {
    lease_path.or(source_root)
}

/// The scene rules' walk and texts, as `prepare` took them.
pub(super) struct PreparedScene {
    pub(super) snapshot: Rc<TreeSnapshot>,
    pub(super) texts: HashMap<String, String>,
}

/// What the rules measured, for as long as nothing can have changed it. A slot is a key of the
/// original's map.
#[derive(Default)]
pub(super) struct Census {
    pub(super) scene_io: Slot<Rc<PreparedScene>>,
    pub(super) asset_ref_guids: Slot<Rc<AssetGuidCensus>>,
    pub(super) known_guids: Slot<Rc<KnownGuidCensus>>,
    pub(super) incomplete_modules: Slot<Rc<Vec<String>>>,
    pub(super) duplicate_assemblies: Slot<Rc<Vec<String>>>,
    pub(super) views: Slot<super::Views>,
    pub(super) wiring: Slot<super::Wiring>,
    pub(super) unregistered_services: Slot<super::Unregistered>,
    pub(super) bypass: Slot<super::Bypasses>,
    pub(super) dangling: Slot<Rc<Vec<String>>>,
    pub(super) unbound_prefabs: Slot<Rc<Vec<String>>>,
    pub(super) empty_test_assemblies: Slot<Rc<Vec<String>>>,
    pub(super) oversized: Slot<Rc<Vec<String>>>,
    pub(super) untested: Slot<Rc<Vec<String>>>,
    pub(super) visual_assets: Slot<usize>,
    pub(super) element_coverage: Slot<Option<Rc<str>>>,
    pub(super) nothing_drawn: Slot<Option<Rc<str>>>,
    pub(super) spec_scope: Slot<Option<Rc<str>>>,
}

pub(super) type Slot<T> = RefCell<Option<T>>;

pub(super) struct Taken {
    generation: u64,
    at: f64,
    values: Rc<Census>,
}

/// The scene rules' reader over the snapshot `prepare` took.
pub(super) struct PreparedIo(Rc<PreparedScene>);

impl SceneWiringIo for PreparedIo {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        let opts = ReplayOptions {
            budget: SCENE_WALK_BUDGET,
            visit_cap: SCENE_WALK_VISIT_CAP,
            follow_links: true,
        };
        self.0.snapshot.replay(dir, matches, opts).files
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        cached_read_file(Some(&self.0.texts), path)
    }

    fn exists(&self, path: &str) -> bool {
        exists(path)
    }
}

impl StradaConformanceGuard {
    /// The current census, started afresh when a tool ran or it aged out.
    pub(super) fn current_census(&self) -> Rc<Census> {
        let now = sb_rt::date_now();
        let mut state = self.state.borrow_mut();
        let generation = state.generation;
        match &state.census {
            Some(taken) if taken.generation == generation && now - taken.at <= CENSUS_TTL_MS => {
                taken.values.clone()
            }
            _ => {
                let values = Rc::new(Census::default());
                state.census = Some(Taken {
                    generation,
                    at: now,
                    values: values.clone(),
                });
                values
            }
        }
    }

    /// A rule's measurement, taken once per census.
    pub(super) fn cached<T: Clone>(
        &self,
        slot: impl Fn(&Census) -> &Slot<T>,
        compute: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, Error> {
        let values = self.current_census();
        let held = slot(&values).borrow().clone();
        if let Some(value) = held {
            return Ok(value);
        }
        let value = compute()?;
        *slot(&values).borrow_mut() = Some(value.clone());
        Ok(value)
    }

    /// The reader `prepare` left, when there is one.
    pub(super) fn scene_io(&self) -> Option<PreparedIo> {
        self.current_census()
            .scene_io
            .borrow()
            .clone()
            .map(PreparedIo)
    }
}
