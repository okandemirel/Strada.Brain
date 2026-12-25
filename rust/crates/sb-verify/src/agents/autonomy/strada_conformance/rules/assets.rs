//! What the run drew, referenced and bound.

use std::collections::HashSet;
use std::rc::Rc;

use sb_codeintel::agents::autonomy::csharp_source::strip_cs_comments;
use sha1::{Digest, Sha1};

use crate::agents::autonomy::spec_scope::{element_code_tokens, extract_scheduled_elements};
use crate::text::{exists, join, read_bytes, read_utf8};

use super::super::project_fs::{
    WALK_BUDGET, asset_referenced_guids, debug_log, frames_written_since, is_art_source_file,
    known_guid_census, manifest_names_registry_packages, module_dir, read_guid_from_meta,
    walk_files, walk_files_with_status,
};
use super::super::{Error, StradaConformanceGuard};

/// Text census of renderers across a project's scenes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneRendererCensus {
    pub scenes: usize,
    pub game_objects: usize,
    pub renderers: usize,
}

pub fn count_scene_renderers_impl(project_path: &str) -> Result<SceneRendererCensus, Error> {
    let scenes_dir = join(&[project_path, "Assets", "Scenes"]);
    let files = if exists(&scenes_dir) {
        let unity = |f: &str| f.ends_with(".unity");
        walk_files(&scenes_dir, WALK_BUDGET, None)
            .into_iter()
            .filter(|f| unity(f))
            .collect()
    } else {
        Vec::new()
    };
    let game_object = re!(r"^--- !u!1 &", "gm");
    let renderer = re!(r"^--- !u!(?:212|23) &", "gm");
    let mut census = SceneRendererCensus::default();
    for scene in files.iter().take(6) {
        // Unreadable scene: not evidence of anything.
        let Ok(body) = read_utf8(scene) else {
            continue;
        };
        census.scenes += 1;
        census.game_objects += game_object.all(&body)?.len();
        census.renderers += renderer.all(&body)?.len();
    }
    Ok(census)
}

/// The text after the last `/` or `\`.
fn base_name(file: &str) -> &str {
    file.rsplit(['/', '\\']).next().unwrap_or(file)
}

fn any_of(names: &[String]) -> String {
    let shown = names.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
    match names.len() {
        n if n > 8 => format!("{shown} and {} more", n - 8),
        _ => shown,
    }
}

impl StradaConformanceGuard {
    /// Why nothing has been seen on screen, when this run owes a picture.
    pub(crate) fn nothing_drawn_reason(&self) -> Result<Option<String>, Error> {
        {
            let state = self.state.borrow();
            // Game code, or anything that puts something on screen.
            if !state.wrote_project_code && state.touched_renderable_files.items().is_empty() {
                return Ok(None);
            }
            // A game never run cannot have frames, and its own gate says that.
            if !state.attempted_playmode_verification {
                return Ok(None);
            }
        }
        let Some(project) = self.project_path() else {
            return Ok(None);
        };

        let recordings = join(&[project, "Recordings"]);
        if !exists(&recordings) {
            return Ok(Some("no frame has ever been captured".to_owned()));
        }
        let png = |f: &str| f.ends_with(".png");
        let older = walk_files_with_status(&recordings, 400, Some(&png));
        // Only frames captured in this run are its evidence; 2s for timestamp granularity. A
        // capture is found by when it was written.
        let since = self.started_at_ms - 2000.0;
        let frames = frames_written_since(&recordings, since);
        if frames.is_empty() && older.files.is_empty() {
            return Ok(Some("no frame has ever been captured".to_owned()));
        }
        if frames.is_empty() {
            let at_least = if older.truncated { "at least " } else { "" };
            return Ok(Some(format!(
                "no frame has been captured in this run ({at_least}{} older frame(s) from an \
                 earlier run exist in Recordings/ and do not count)",
                older.files.len()
            )));
        }

        let mut digests = HashSet::new();
        for frame in frames.iter().take(60) {
            // An unreadable frame proves nothing either way.
            if let Ok(bytes) = read_bytes(frame) {
                digests.insert(Sha1::digest(&bytes).to_vec());
            }
        }
        if digests.is_empty() {
            return Ok(None);
        }
        if digests.len() == 1 {
            return Ok(Some(format!(
                "all {} captured frames are identical",
                frames.len()
            )));
        }

        // Frames can differ only because an overlay changes over an empty scene: ask for a
        // quarter distinct and name the census as context.
        let sampled = frames.len().min(60);
        let ratio = digests.len() as f64 / sampled as f64;
        if ratio >= 0.25 {
            return Ok(None);
        }
        let census = count_scene_renderers_impl(project)?;
        Ok(Some(format!(
            "frames vary too little to prove drawing: {}/{sampled} distinct ({}%); the scene \
             instantiates {} GameObject(s) and {} renderer(s) — whatever the game is meant to \
             show was never added to what the camera sees",
            digests.len(),
            sb_js::number::number_to_string(sb_js::number::round(ratio * 100.0)),
            census.game_objects,
            census.renderers
        )))
    }

    /// References in a module's assets that resolve to nothing.
    pub(crate) fn dangling_asset_references(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let assets_root = join(&[project, "Assets"]);
        if !exists(&assets_root) {
            return Ok(Rc::default());
        }

        // Registry packages live in Library/PackageCache; without it their guids are unknown.
        let package_cache = join(&[project, "Library", "PackageCache"]);
        if !exists(&package_cache) && manifest_names_registry_packages(project) {
            debug_log(
                "Registry packages not cached; not judging dangling references",
                [("projectPath", project)],
            );
            return Ok(Rc::default());
        }
        let census = self.cached(
            |c| &c.known_guids,
            || {
                Ok(Rc::new(known_guid_census(&[
                    assets_root.clone(),
                    join(&[project, "Packages"]),
                    package_cache.clone(),
                ])))
            },
        )?;
        if census.known.is_empty() {
            return Ok(Rc::default());
        }
        if !census.complete {
            // A truncated census cannot tell a missing guid from an unread one.
            debug_log(
                "Guid census truncated; not judging dangling references",
                [("projectPath", project)],
            );
            return Ok(Rc::default());
        }

        let reference = re!(r"guid:\s*([a-f0-9]{32})", "gu");
        // Unity's built-in resources use an all-zero guid with one nibble set.
        let built_in = re!(r"^0{16}[0-9a-f]0{15}$", "u");
        let mut out = Vec::new();
        for module_root in &roots {
            let root = module_dir(project, module_root);
            if !exists(&root) {
                continue;
            }
            for file in walk_files(&root, WALK_BUDGET, None) {
                if !file.ends_with(".asset") {
                    continue;
                }
                let Ok(body) = read_utf8(&file) else {
                    continue;
                };
                let mut seen = HashSet::new();
                let mut missing: Vec<String> = Vec::new();
                for guid in reference
                    .all(&body)?
                    .iter()
                    .filter_map(|m| crate::re::group(m, 1))
                {
                    if built_in.test(&guid)? {
                        continue;
                    }
                    if !census.known.contains(&guid) && seen.insert(guid.clone()) {
                        missing.push(guid);
                    }
                }
                if !missing.is_empty() {
                    let base = base_name(&file);
                    let name = base.strip_suffix(".asset").unwrap_or(base);
                    let short: Vec<&str> =
                        missing.iter().map(|g| g.get(..8).unwrap_or(g)).collect();
                    out.push(format!("{name} -> {}", short.join(", ")));
                }
            }
        }
        Ok(Rc::new(out))
    }

    /// Configs that hold prefabs and that nothing ever instantiated.
    pub(crate) fn unbound_prefab_configs(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let assets_root = join(&[project, "Assets"]);
        if !exists(&assets_root) {
            return Ok(Rc::default());
        }

        // A class declared as a ScriptableObject, a ModuleConfig, or another *Config base.
        let config = re!(
            r"\bclass\s+\w+(?:<[^>{]*>)?\s*:\s*(?:[\w.]+\.)?(?:ScriptableObject|\w*Config)\b",
            "u"
        );
        let prefab_field = re!(
            r"\[SerializeField\][^;]{0,120}\bGameObject\b[^;]{0,80};",
            "gu"
        );
        let guid_of = re!(r"guid:\s*([a-f0-9]{32})", "u");
        let mut out = Vec::new();
        for module_root in &roots {
            let root = module_dir(project, module_root);
            if !exists(&root) {
                continue;
            }
            for script in walk_files(&root, WALK_BUDGET, None) {
                if !script.ends_with(".cs") {
                    continue;
                }
                let Ok(source) = read_utf8(&script) else {
                    continue;
                };
                // A commented-out field declares nothing.
                let units: Vec<u16> = source.encode_utf16().collect();
                let code = strip_cs_comments(&units, false)?.to_string_lossy();
                // Only a config is instantiated as an .asset.
                if !config.test(&code)? {
                    continue;
                }
                let fields = prefab_field.all(&code)?.len();
                if fields == 0 {
                    continue;
                }
                // No .meta yet: Unity has not imported it, so say nothing.
                let Ok(meta) = read_utf8(&format!("{script}.meta")) else {
                    continue;
                };
                let Some(guid) = guid_of.group(&meta)?.filter(|g| !g.is_empty()) else {
                    continue;
                };
                let references = self.cached(
                    |c| &c.asset_ref_guids,
                    || Ok(Rc::new(asset_referenced_guids(&assets_root)?)),
                )?;
                if references.truncated {
                    // "Nothing references it" is not known: do not accuse.
                    debug_log(
                        "Asset-reference walk truncated; not accusing",
                        [("assetsRoot", &assets_root), ("guid", &guid)],
                    );
                    continue;
                }
                if !references.guids.contains(&guid) {
                    let base = base_name(&script);
                    let name = base.strip_suffix(".cs").unwrap_or(base);
                    out.push(format!(
                        "{name} ({fields} prefab field(s), no .asset instance)"
                    ));
                }
            }
        }
        Ok(Rc::new(out))
    }

    /// Why this run should look at what the user already owns, if it should.
    pub(crate) fn assets_unsourced_reason(&self) -> Result<Option<String>, Error> {
        let (wrote, attempted) = {
            let state = self.state.borrow();
            if state.searched_owned_assets {
                return Ok(None);
            }
            let made = state.authored_art_files.items();
            if !made.is_empty() {
                let shown = made.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                let more = match made.len() {
                    n if n > 5 => format!(", and {} more", n - 5),
                    _ => String::new(),
                };
                return Ok(Some(format!(
                    "this run originated {} art file(s) without ever asking what the user already \
                     owns: {shown}{more}",
                    made.len()
                )));
            }
            (
                state.wrote_project_code,
                state.attempted_playmode_verification,
            )
        };
        // Only once the game has been assembled and run.
        if !wrote || !attempted {
            return Ok(None);
        }
        let visual = self.cached(
            |c| &c.visual_assets,
            || Ok(self.project_visual_asset_count()),
        )?;
        if visual > 0 {
            return Ok(None);
        }
        Ok(Some(
            "this game has been assembled and played, and contains no art whatsoever — no sprite, \
             no mesh, no prefab — so there is nothing in it to draw"
                .to_owned(),
        ))
    }

    /// Whether each scheduled element has art, bound into something that renders it.
    pub(crate) fn element_asset_coverage_reason(&self) -> Result<Option<String>, Error> {
        {
            let state = self.state.borrow();
            if !state.wrote_project_code || !state.attempted_playmode_verification {
                return Ok(None);
            }
        }
        let Some(project) = self.project_path() else {
            return Ok(None);
        };
        let elements = self
            .design_doc_text(project)
            .and_then(|text| extract_scheduled_elements(&text, None).ok());
        let Some(elements) = elements.filter(|e| !e.is_empty()) else {
            return Ok(None);
        };

        let assets_root = join(&[project, "Assets"]);
        if !exists(&assets_root) {
            return Ok(Some(format!(
                "no Assets/ folder exists, so none of the {} scheduled elements has art",
                elements.len()
            )));
        }

        let norm = |s: &str| -> String {
            sb_js::to_lower_case(s)
                .chars()
                .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                .collect()
        };
        // `name.replace(/\.[^.]+$/, "")`
        let stem = |file: &str| -> String {
            let base = base_name(file);
            match base.rsplit_once('.') {
                Some((stem, ext)) if !ext.is_empty() => norm(stem),
                _ => norm(base),
            }
        };
        let bind_target = re!(r"\.(prefab|asset|unity|mat|controller|playable)$", "i");
        let binds = |f: &str| bind_target.test(f).unwrap_or(false);
        // One budgeted walk, filtered inside so the budget counts relevant files.
        let relevant = |f: &str| is_art_source_file(f) || binds(f);
        let relevant_files = walk_files(&assets_root, 12_000, Some(&relevant));
        let art_files: Vec<&String> = relevant_files
            .iter()
            .filter(|f| is_art_source_file(f))
            .collect();
        let art_names: Vec<String> = art_files.iter().map(|f| stem(f)).collect();
        let bind_targets: Vec<&String> = relevant_files.iter().filter(|f| binds(f)).collect();

        // Every guid any bind target references, read once.
        let reference = re!(r"guid: ([0-9a-f]{32})", "gi");
        let guids_in = |file: &str| -> Result<Vec<String>, Error> {
            // Unreadable bind target says nothing.
            let Ok(text) = read_utf8(file) else {
                return Ok(Vec::new());
            };
            Ok(reference
                .all(&text)?
                .iter()
                .filter_map(|m| crate::re::group(m, 1))
                .map(|g| sb_js::to_lower_case(&g))
                .collect())
        };
        let mut referenced = HashSet::new();
        for file in &bind_targets {
            referenced.extend(guids_in(file)?);
        }
        let art_guids: HashSet<String> = art_files
            .iter()
            .filter_map(|f| read_guid_from_meta(&format!("{f}.meta")))
            .map(|g| sb_js::to_lower_case(&g))
            .collect();

        let mut missing = Vec::new();
        let mut unbound = Vec::new();
        for element in &elements {
            let tokens: Vec<String> = element_code_tokens(&element.name)?
                .iter()
                .map(|t| norm(t))
                .filter(|t| !t.is_empty())
                .collect();
            let named = |n: &str| tokens.iter().any(|t| n.contains(t.as_str()));
            let found = art_names
                .iter()
                .position(|n| named(n))
                .and_then(|at| art_files.get(at));
            let Some(art) = found else {
                // Bought art rarely carries the element's name: a prefab or scene named after
                // the element that references any art guid is coverage.
                let mut bound = false;
                for file in bind_targets.iter().filter(|f| named(&stem(f))) {
                    if guids_in(file)?.iter().any(|g| art_guids.contains(g)) {
                        bound = true;
                        break;
                    }
                }
                if !bound {
                    missing.push(element.name.clone());
                }
                continue;
            };
            // Unreadable meta: cannot prove unbound.
            let Some(guid) = read_guid_from_meta(&format!("{art}.meta")) else {
                continue;
            };
            if !referenced.contains(&sb_js::to_lower_case(&guid)) {
                unbound.push(element.name.clone());
            }
        }

        if missing.is_empty() && unbound.is_empty() {
            return Ok(None);
        }
        let mut parts = Vec::new();
        if !missing.is_empty() {
            parts.push(format!(
                "{} scheduled element(s) have NO art asset at all: {}",
                missing.len(),
                any_of(&missing)
            ));
        }
        if !unbound.is_empty() {
            parts.push(format!(
                "{} element(s) have art that no prefab/asset/scene references (it draws \
                 nothing): {}",
                unbound.len(),
                any_of(&unbound)
            ));
        }
        Ok(Some(parts.join("; ")))
    }

    /// Art the project can render, under `Assets/` only.
    fn project_visual_asset_count(&self) -> usize {
        let Some(project) = self.project_path() else {
            // Unknown project: never accuse it of being empty.
            return 1;
        };
        let assets = join(&[project, "Assets"]);
        if !exists(&assets) {
            return 0;
        }
        let visual =
            |f: &str| is_art_source_file(f) || sb_js::to_lower_case(f).ends_with(".prefab");
        walk_files(&assets, WALK_BUDGET, Some(&visual)).len()
    }
}
