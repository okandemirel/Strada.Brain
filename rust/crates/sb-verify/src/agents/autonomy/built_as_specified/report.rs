//! The measurement and its report.

use crate::agents::autonomy::project_walk::io as fs_call;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::path::basename;
use sb_js::{JsError, slice16};

use crate::agents::autonomy::asset_provenance::{
    AudioClipMeasure, MeshRefusalContext, SynthesisKind, is_procedural_mesh_file,
    is_procedural_mesh_file_async, measure_audio_bytes, measure_audio_clip,
    procedural_mesh_refusal,
};
use crate::agents::autonomy::project_walk::{
    Matcher, READ_CONCURRENCY, ReplayOptions, TreeSnapshot, for_each_file_text, snapshot_tree,
};
use crate::re::group;
use crate::text::{exists, join, plural, read_utf8, relative, sort_strings};
use crate::unity::project_fs::SceneWiringIo;

use super::asset_graph::{
    collect_guids, is_scaffolding_scene, is_test_or_editor_path, read_enabled_build_scenes,
};
use super::code_scan::{is_runtime_script, strip_comments};
use super::media::png::{
    PLACEHOLDER_GRADE_RULE, PngGrade, classify_png, classify_png_bytes, newest_first,
};
use super::project_files::{
    ASSET_WALK_BUDGET, BuiltAsSpecifiedIo, DefaultBuiltAsSpecifiedIo, WALK_VISIT_CAP,
    last_walk_visit_cap_hit, set_last_walk_visit_cap_hit, walk,
};
use super::refusals::{Totals, placeholder_art_refusal, structural_refusal};
use super::tally::{OrderedSet, Tally, merge_tally, scan_unity_file};

/// A clip shorter than this is a blip, whatever it is named.
const SHORT_AUDIO_SECONDS: f64 = 0.5;

fn is_model(p: &str) -> bool {
    re!(r"\.(?:fbx|obj|blend|dae|gltf|glb|3ds|max|ma|mb)$", "iu")
        .test(p)
        .unwrap_or(false)
}

fn is_sprite(p: &str) -> bool {
    re!(r"\.(?:png|jpg|jpeg|psd|tga|exr|tif|tiff)$", "iu")
        .test(p)
        .unwrap_or(false)
}

/// Movie files: a video-driven game's visible content.
fn is_video(p: &str) -> bool {
    re!(r"\.(?:mp4|mov|webm|m4v|avi)$", "iu")
        .test(p)
        .unwrap_or(false)
}

fn is_audio(p: &str) -> bool {
    re!(r"\.(?:wav|ogg|mp3|aif|aiff|flac)$", "iu")
        .test(p)
        .unwrap_or(false)
}

/// What the scene-and-script walk lists: sidecars, Unity YAML and runtime code.
fn is_measured_file(p: &str) -> bool {
    re!(
        r"\.(?:meta|prefab|asset|unity|cs|mat|controller|overrideController|playable|spriteatlas|anim)$",
        "iu"
    )
    .test(p)
    .unwrap_or(false)
}

/// What the art walk lists: prefabs, models, textures and audio.
fn is_art_file(p: &str) -> bool {
    re!(
        r"\.(?:prefab|fbx|obj|blend|dae|gltf|glb|png|jpg|jpeg|psd|tga|exr|wav|ogg|mp3|aif|aiff|flac)$",
        "iu"
    )
    .test(p)
    .unwrap_or(false)
}

fn is_followable(p: &str) -> bool {
    re!(
        r"\.(?:prefab|asset|unity|mat|controller|overrideController|playable|spriteatlas|anim)$",
        "iu"
    )
    .test(p)
    .unwrap_or(false)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneStructure {
    /// Project-relative path exactly as `EditorBuildSettings` lists it.
    pub scene: String,
    /// The scene is listed in the build but the file is not on disk.
    pub missing: bool,
    /// A test-runner scene, or one under Assets/Tests or Assets/Editor.
    pub scaffolding: bool,
    /// Renderer components in the scene file itself.
    pub renderers_in_scene: usize,
    /// Of the scene's own and placed renderers, those that draw the WORLD.
    pub world_renderers_shipped: usize,
    /// Renderer components inside the prefabs the scene PLACES.
    pub renderers_in_placed_prefabs: usize,
    /// Renderer components in prefabs the scene only REFERENCES.
    pub renderers_in_referenced_prefabs: usize,
    /// Mesh-drawing renderers, placed only.
    pub mesh_renderers: usize,
    /// `SpriteRenderers`, placed only.
    pub sprite_renderers: usize,
    /// Material/mesh/sprite references pointing at an asset of this project.
    pub project_refs: usize,
    /// Project references that RESOLVE to a real sprite, model or movie file.
    pub resolved_art_refs: usize,
    /// Material/mesh/sprite references pointing at a Unity built-in id.
    pub built_in_refs: usize,
    /// Distinct built-in ids seen, named where the name is certain.
    pub built_in_ids: Vec<String>,
    /// Imported model files a PLACED renderer or `MeshFilter` binds.
    pub models_bound: Vec<String>,
    /// Movie files a shipped scene binds.
    pub video_clips_bound: Vec<String>,
    pub cameras_orthographic: usize,
    pub cameras_perspective: usize,
    /// What the scene FILE itself holds, placed prefabs excluded.
    pub game_objects: usize,
    pub prefab_instances: usize,
    /// Distinct `MonoBehaviour` class names on the scene's own objects, sorted.
    pub scripts: Vec<String>,
    /// Sound, motion and effects in the scene and the prefabs it PLACES.
    pub audio_sources: usize,
    pub audio_sources_bound: usize,
    pub animators: usize,
    pub animators_bound: usize,
    pub animations: usize,
    pub particle_systems: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtInventory {
    pub prefabs: usize,
    pub models: usize,
    pub sprites: usize,
    /// Sprite textures that measure as flat procedural shapes, not drawn art.
    pub placeholder_sprites: usize,
    /// Audio clips under Assets/.
    pub audio: usize,
    /// Clips whose bytes equal another clip's.
    pub duplicate_audio: usize,
    /// Clips shorter than half a second (WAV only).
    pub short_audio: usize,
    /// Models and clips that carry a generator's own mark; absent reads as none.
    pub procedural_models: Option<usize>,
    pub synthesized_audio: Option<usize>,
    pub synthesized_music: Option<usize>,
}

/// What a play-through saw on screen at the end of play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeSceneEvidence {
    pub world_renderers: f64,
    pub sprite_renderers: f64,
    pub mesh_renderers: f64,
    pub sprites: Vec<String>,
    pub meshes: Vec<String>,
    pub primitive_meshes: f64,
    pub audio_sources: f64,
    pub audio_playing: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuiltAsSpecifiedReport {
    /// Whether the check could measure anything at all.
    pub measured: bool,
    /// Every enabled scene in build order; index 0 is Unity's entry scene.
    pub scenes: Vec<SceneStructure>,
    /// Scenes judged as shipped work (scaffolding excluded).
    pub shipped_scenes: Vec<SceneStructure>,
    pub shipped_renderers: usize,
    pub shipped_world_renderers: usize,
    pub referenced_only_renderers: usize,
    pub shipped_project_refs: usize,
    pub shipped_built_in_refs: usize,
    pub shipped_mesh_renderers: usize,
    pub shipped_sprite_renderers: usize,
    pub shipped_audio_sources: usize,
    pub shipped_audio_sources_bound: usize,
    pub shipped_animators: usize,
    pub shipped_animators_bound: usize,
    pub shipped_animations: usize,
    pub shipped_particle_systems: usize,
    /// Project audio clips reached by any shipped scene.
    pub reachable_audio_clips: usize,
    pub animator_controllers: usize,
    pub animation_clips: usize,
    pub art_inventory: ArtInventory,
    /// Project art no enabled scene reaches, transitively, by guid.
    pub unbound_prefabs: Vec<String>,
    pub unbound_models: Vec<String>,
    pub unbound_sprites: Vec<String>,
    pub placeholder_sprite_paths: Vec<String>,
    /// How many of those a shipped scene reaches: they lead the list.
    pub bound_placeholder_sprites: usize,
    /// Runtime scripts that build geometry with `CreatePrimitive`/`PrimitiveType`.
    pub primitive_scripts: Vec<String>,
    pub primitive_call_sites: usize,
    /// Set ONLY on the strong, unambiguous case.
    pub refusal: Option<String>,
    /// Everything measured that is worth saying but never worth refusing over.
    pub disclosures: Vec<String>,
    /// What could not be measured. A skipped check must not read like a pass.
    pub incomplete: Vec<String>,
}

fn count(n: usize) -> Value {
    #[allow(clippy::cast_precision_loss)] // counts of files
    Value::from(n as f64)
}

fn texts(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.as_str())).collect())
}

fn record(properties: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in properties {
        object.insert(key, value);
    }
    Value::Object(object)
}

impl SceneStructure {
    /// The object as the original builds it, in its key order.
    pub fn to_json(&self) -> Value {
        let head = [
            ("scene", Value::from(self.scene.as_str())),
            ("missing", Value::from(self.missing)),
            ("scaffolding", Value::from(self.scaffolding)),
            ("renderersInScene", count(self.renderers_in_scene)),
            (
                "renderersInPlacedPrefabs",
                count(self.renderers_in_placed_prefabs),
            ),
            ("worldRenderersShipped", count(self.world_renderers_shipped)),
            (
                "renderersInReferencedPrefabs",
                count(self.renderers_in_referenced_prefabs),
            ),
            ("meshRenderers", count(self.mesh_renderers)),
            ("spriteRenderers", count(self.sprite_renderers)),
        ];
        let resolved = ("resolvedArtRefs", count(self.resolved_art_refs));
        let video = ("videoClipsBound", texts(&self.video_clips_bound));
        let refs = [
            ("projectRefs", count(self.project_refs)),
            ("builtInRefs", count(self.built_in_refs)),
            ("builtInIds", texts(&self.built_in_ids)),
            ("modelsBound", texts(&self.models_bound)),
        ];
        let tail = [
            ("camerasOrthographic", count(self.cameras_orthographic)),
            ("camerasPerspective", count(self.cameras_perspective)),
            ("gameObjects", count(self.game_objects)),
            ("prefabInstances", count(self.prefab_instances)),
            ("scripts", texts(&self.scripts)),
            ("audioSources", count(self.audio_sources)),
            ("audioSourcesBound", count(self.audio_sources_bound)),
            ("animators", count(self.animators)),
            ("animatorsBound", count(self.animators_bound)),
            ("animations", count(self.animations)),
            ("particleSystems", count(self.particle_systems)),
        ];
        let mut properties: Vec<(&str, Value)> = head.into_iter().collect();
        let [project, built_in, ids, models] = refs;
        // The literal of a missing scene orders these differently.
        if self.missing {
            properties.extend([resolved, video, project, built_in, ids, models]);
        } else {
            properties.extend([project, resolved, built_in, ids, models, video]);
        }
        properties.extend(tail);
        record(properties)
    }
}

impl ArtInventory {
    pub fn to_json(&self) -> Value {
        let mut properties = vec![
            ("prefabs", count(self.prefabs)),
            ("models", count(self.models)),
            ("sprites", count(self.sprites)),
            ("placeholderSprites", count(self.placeholder_sprites)),
            ("audio", count(self.audio)),
            ("duplicateAudio", count(self.duplicate_audio)),
            ("shortAudio", count(self.short_audio)),
        ];
        for (key, value) in [
            ("proceduralModels", self.procedural_models),
            ("synthesizedAudio", self.synthesized_audio),
            ("synthesizedMusic", self.synthesized_music),
        ] {
            if let Some(n) = value {
                properties.push((key, count(n)));
            }
        }
        record(properties)
    }
}

impl BuiltAsSpecifiedReport {
    /// The object as the original builds it, in its key order; a `refusal` of `undefined` is
    /// left out, as `JSON.stringify` leaves it.
    pub fn to_json(&self) -> Value {
        let scenes = |list: &[SceneStructure]| {
            Value::Array(list.iter().map(SceneStructure::to_json).collect())
        };
        let mut properties = vec![
            ("scenes", scenes(&self.scenes)),
            ("shippedScenes", scenes(&self.shipped_scenes)),
            ("shippedRenderers", count(self.shipped_renderers)),
            ("shippedWorldRenderers", count(self.shipped_world_renderers)),
            (
                "referencedOnlyRenderers",
                count(self.referenced_only_renderers),
            ),
            ("shippedProjectRefs", count(self.shipped_project_refs)),
            ("shippedBuiltInRefs", count(self.shipped_built_in_refs)),
            ("shippedMeshRenderers", count(self.shipped_mesh_renderers)),
            (
                "shippedSpriteRenderers",
                count(self.shipped_sprite_renderers),
            ),
            ("shippedAudioSources", count(self.shipped_audio_sources)),
            (
                "shippedAudioSourcesBound",
                count(self.shipped_audio_sources_bound),
            ),
            ("shippedAnimators", count(self.shipped_animators)),
            ("shippedAnimatorsBound", count(self.shipped_animators_bound)),
            ("shippedAnimations", count(self.shipped_animations)),
            (
                "shippedParticleSystems",
                count(self.shipped_particle_systems),
            ),
            ("reachableAudioClips", count(self.reachable_audio_clips)),
            ("animatorControllers", count(self.animator_controllers)),
            ("animationClips", count(self.animation_clips)),
            ("artInventory", self.art_inventory.to_json()),
            ("unboundPrefabs", texts(&self.unbound_prefabs)),
            ("unboundModels", texts(&self.unbound_models)),
            ("unboundSprites", texts(&self.unbound_sprites)),
            (
                "placeholderSpritePaths",
                texts(&self.placeholder_sprite_paths),
            ),
            (
                "boundPlaceholderSprites",
                count(self.bound_placeholder_sprites),
            ),
            ("primitiveScripts", texts(&self.primitive_scripts)),
            ("primitiveCallSites", count(self.primitive_call_sites)),
            ("disclosures", texts(&self.disclosures)),
            ("measured", Value::from(self.measured)),
            ("incomplete", texts(&self.incomplete)),
        ];
        if let Some(refusal) = &self.refusal {
            properties.push(("refusal", Value::from(refusal.as_str())));
        }
        record(properties)
    }
}

/// What one scene FILE holds, in a clause a sprint can act on.
pub fn describe_scene_composition(scene: &SceneStructure) -> String {
    if scene.missing {
        return "the file is not on disk".to_owned();
    }
    let mut parts = vec![
        format!(
            "{} GameObject{}",
            scene.game_objects,
            plural(scene.game_objects)
        ),
        format!(
            "{} placed prefab instance{}",
            scene.prefab_instances,
            plural(scene.prefab_instances)
        ),
    ];
    if !scene.scripts.is_empty() {
        let shown: Vec<&str> = scene.scripts.iter().take(6).map(String::as_str).collect();
        let more = if scene.scripts.len() > shown.len() {
            format!(", +{} more", scene.scripts.len() - shown.len())
        } else {
            String::new()
        };
        parts.push(format!(
            "script{} {}{more}",
            plural(scene.scripts.len()),
            shown.join(", ")
        ));
    }
    parts.join(", ")
}

#[derive(Clone, Debug, Default)]
pub struct AssessOptions {
    /// Tests shrink the walk budget to exercise the truncation disclosure.
    pub walk_budget: Option<usize>,
    pub runtime: Option<RuntimeSceneEvidence>,
    pub art_direction: Option<String>,
}

/// The default reader with the walk's budget: a shrunken one really truncates.
struct Budgeted(usize);

impl SceneWiringIo for Budgeted {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        walk(dir, matches, self.0)
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        DefaultBuiltAsSpecifiedIo.read_file(path)
    }

    fn exists(&self, path: &str) -> bool {
        exists(path)
    }
}

impl BuiltAsSpecifiedIo for Budgeted {}

/// The first of each path in build order, sorted.
fn sorted_set(items: impl Iterator<Item = String>) -> Vec<String> {
    let mut set = OrderedSet::default();
    for item in items {
        set.add(&item);
    }
    let mut out = set.items;
    sort_strings(&mut out);
    out
}

/// guid → project-relative path, in the order the guids were first seen.
#[derive(Default)]
struct Guids {
    pairs: Vec<(String, String)>,
    at: HashMap<String, usize>,
}

impl Guids {
    fn set(&mut self, guid: String, path: String) {
        match self.at.get(&guid).and_then(|&i| self.pairs.get_mut(i)) {
            Some(pair) => pair.1 = path,
            None => {
                self.at.insert(guid.clone(), self.pairs.len());
                self.pairs.push((guid, path));
            }
        }
    }

    fn get(&self, guid: &str) -> Option<&str> {
        self.at
            .get(guid)
            .and_then(|&i| self.pairs.get(i))
            .map(|pair| pair.1.as_str())
    }
}

/// What the runtime scripts say.
#[derive(Default)]
struct Code {
    primitive_scripts: Vec<String>,
    primitive_call_sites: usize,
    /// Does any runtime script turn a `VideoPlayer` on or start it?
    video_script_control: bool,
}

fn read_code(
    project_root: &str,
    files: &[String],
    io: &dyn BuiltAsSpecifiedIo,
) -> Result<Code, JsError> {
    let primitive = re!(
        r"\bGameObject\s*\.\s*CreatePrimitive\b|\bPrimitiveType\s*\.\s*[A-Z]",
        "u"
    );
    let call = re!(r"\bCreatePrimitive\s*\(", "gu");
    // The two halves are collected PROJECT-WIDE and matched by IDENTIFIER.
    let declared = re!(r"\bVideoPlayer\s+([A-Za-z_][A-Za-z0-9_]*)\b", "gu");
    let activated = re!(
        r"\b([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*(?:enabled\s*=\s*true|Play\s*\()",
        "gu"
    );
    // …and a component switched on through its GameObject counts as well.
    let through_object = re!(
        r"\b([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*gameObject\s*\.\s*SetActive\s*\(\s*true\s*\)",
        "gu"
    );
    let mut code = Code::default();
    let mut fields = HashSet::new();
    let mut identifiers = HashSet::new();
    for rel in files {
        if !rel.ends_with(".cs") || !is_runtime_script(rel)? {
            continue;
        }
        let Ok(text) = io.read_file(&join(&[project_root, rel])) else {
            continue;
        };
        let clean = strip_comments(&text)?;
        if primitive.test(&clean)? {
            code.primitive_scripts.push(rel.clone());
            code.primitive_call_sites += call.all(&clean)?.len();
        }
        fields.extend(declared.all(&clean)?.iter().filter_map(|m| group(m, 1)));
        identifiers.extend(activated.all(&clean)?.iter().filter_map(|m| group(m, 1)));
        identifiers.extend(
            through_object
                .all(&clean)?
                .iter()
                .filter_map(|m| group(m, 1)),
        );
    }
    code.video_script_control = fields.iter().any(|f| identifiers.contains(f));
    Ok(code)
}

struct Measure<'a> {
    project_root: &'a str,
    io: &'a dyn BuiltAsSpecifiedIo,
    file_set: HashSet<&'a str>,
    guid_to_path: &'a Guids,
    implicitly_reachable: &'a [String],
    video_script_control: bool,
    bound_guids: HashSet<String>,
    incomplete: Vec<String>,
}

impl Measure<'_> {
    fn followed(&self, target: &str) -> std::io::Result<String> {
        self.io.read_file(&join(&[self.project_root, target]))
    }

    /// The structure of one enabled scene; `None` where its contents are unmeasured.
    fn scene(&mut self, scene_path: &str) -> Result<Option<SceneStructure>, JsError> {
        let abs = join(&[self.project_root, scene_path]);
        let scaffolding = is_scaffolding_scene(scene_path)?;
        let mut structure = SceneStructure {
            scene: scene_path.to_owned(),
            scaffolding,
            ..SceneStructure::default()
        };
        if !self.io.exists(&abs) {
            structure.missing = true;
            self.incomplete.push(format!(
                "{scene_path} is enabled in Build Settings but the file is not on disk"
            ));
            return Ok(Some(structure));
        }

        let Ok(scene_text) = self.io.read_file(&abs) else {
            self.incomplete.push(format!(
                "{scene_path} could not be read — its contents are unmeasured"
            ));
            return Ok(None);
        };
        if slice16(&scene_text, 0, Some(4096)).contains('\0') {
            // Force Binary / Mixed serialization: nothing here is text to scan.
            self.incomplete.push(format!(
                "{scene_path} is binary-serialized, not text — its contents are unmeasured"
            ));
            return Ok(None);
        }
        let mut own = Tally::default();
        scan_unity_file(&scene_text, &mut own, self.video_script_control)?;
        let (placed, placed_files) = self.placed(scene_path, &own)?;
        let referenced = self.referenced(scene_path, &scene_text, &placed_files)?;

        let resolved: Vec<&str> = own
            .ref_guids
            .items
            .iter()
            .chain(&placed.ref_guids.items)
            .filter_map(|g| self.guid_to_path.get(g))
            .collect();
        let owned = |keep: fn(&str) -> bool| {
            sorted_set(resolved.iter().filter(|p| keep(p)).map(|p| (*p).to_owned()))
        };
        structure.renderers_in_scene = own.renderers;
        structure.renderers_in_placed_prefabs = placed.renderers;
        structure.world_renderers_shipped = own.world_renderers + placed.world_renderers;
        structure.renderers_in_referenced_prefabs = referenced.renderers;
        structure.mesh_renderers = own.mesh_renderers + placed.mesh_renderers;
        structure.sprite_renderers = own.sprite_renderers + placed.sprite_renderers;
        structure.project_refs = own.project_refs + placed.project_refs;
        // …of which these RESOLVE to a file in the project.
        structure.resolved_art_refs = resolved
            .iter()
            .filter(|p| is_sprite(p) || is_model(p) || is_video(p))
            .count();
        structure.built_in_refs = own.built_in_refs + placed.built_in_refs;
        structure.built_in_ids = sorted_set(
            own.built_in_ids
                .items
                .iter()
                .chain(&placed.built_in_ids.items)
                .cloned(),
        );
        structure.models_bound = owned(is_model);
        structure.video_clips_bound = owned(is_video);
        structure.cameras_orthographic = own.cameras_orthographic;
        structure.cameras_perspective = own.cameras_perspective;
        // `own` only, never `placed`: this measures what the SCENE holds.
        structure.game_objects = own.game_objects;
        structure.prefab_instances = own.prefab_instances;
        structure.scripts = sorted_set(own.scripts.items.iter().cloned());
        structure.audio_sources = own.audio_sources + placed.audio_sources;
        structure.audio_sources_bound =
            own.audio_sources_with_clip + placed.audio_sources_with_clip;
        structure.animators = own.animators + placed.animators;
        structure.animators_bound =
            own.animators_with_controller + placed.animators_with_controller;
        structure.animations = own.animations + placed.animations;
        structure.particle_systems = own.particle_systems + placed.particle_systems;
        Ok(Some(structure))
    }

    /// PLACED: prefab instances the scene actually contains, followed recursively through
    /// nested instances. This is what the scene renders.
    fn placed(
        &mut self,
        scene_path: &str,
        own: &Tally,
    ) -> Result<(Tally, HashSet<String>), JsError> {
        let mut placed = Tally::default();
        let mut placed_files = HashSet::new();
        let mut queue: VecDeque<String> = own.prefab_guids.items.iter().cloned().collect();
        let mut seen: HashSet<String> = queue.iter().cloned().collect();
        while placed_files.len() < 2_000 {
            let Some(guid) = queue.pop_front() else { break };
            let target = self.guid_to_path.get(&guid);
            // Dragging an FBX into the Hierarchy writes a PrefabInstance whose source is the
            // model itself.
            if target.is_some_and(is_model) {
                placed.renderers += 1;
                placed.world_renderers += 1;
                placed.mesh_renderers += 1;
                placed.project_refs += 1;
                placed.ref_guids.add(&guid);
                continue;
            }
            let Some(target) =
                target.filter(|t| t.ends_with(".prefab") && self.file_set.contains(t))
            else {
                continue;
            };
            let target = target.to_owned();
            placed_files.insert(target.clone());
            let Ok(text) = self.followed(&target) else {
                self.incomplete.push(format!(
                    "{target} (placed in {scene_path}) could not be read"
                ));
                continue;
            };
            let mut nested = Tally::default();
            scan_unity_file(&text, &mut nested, self.video_script_control)?;
            merge_tally(&mut placed, &nested);
            for g in &nested.prefab_guids.items {
                if seen.insert(g.clone()) {
                    queue.push_back(g.clone());
                }
            }
        }
        Ok((placed, placed_files))
    }

    /// REACHABLE: everything the scene mentions by guid, transitively through prefabs and
    /// config assets. Used to decide what art nothing binds.
    fn referenced(
        &mut self,
        scene_path: &str,
        scene_text: &str,
        placed_files: &HashSet<String>,
    ) -> Result<Tally, JsError> {
        let mut reach = HashSet::new();
        let mut queue = VecDeque::new();
        let mentioned = collect_guids(scene_text)?;
        for g in mentioned.iter().chain(self.implicitly_reachable) {
            if reach.insert(g.clone()) {
                queue.push_back(g.clone());
            }
        }
        let mut referenced = Tally::default();
        let mut expanded = 0;
        while expanded < 4_000 {
            let Some(guid) = queue.pop_front() else { break };
            let Some(target) = self
                .guid_to_path
                .get(&guid)
                .filter(|t| is_followable(t) && self.file_set.contains(t))
            else {
                continue;
            };
            let target = target.to_owned();
            expanded += 1;
            let Ok(text) = self.followed(&target) else {
                self.incomplete.push(format!(
                    "{target} (reached from {scene_path}) could not be read"
                ));
                continue;
            };
            if target.ends_with(".prefab") && !placed_files.contains(&target) {
                let mut tally = Tally::default();
                scan_unity_file(&text, &mut tally, self.video_script_control)?;
                merge_tally(&mut referenced, &tally);
            }
            for g in collect_guids(&text)? {
                if reach.insert(g.clone()) {
                    queue.push_back(g);
                }
            }
        }
        if !queue.is_empty() {
            self.incomplete.push(format!(
                "{scene_path}: the reference walk hit its 4000-file budget — {} references were not followed, so art they reach may be reported as unbound when it is not",
                queue.len()
            ));
        }
        self.bound_guids.extend(reach);
        Ok(referenced)
    }
}

/// What the art walk found.
#[derive(Default)]
struct Art {
    prefabs: usize,
    models: usize,
    sprites: usize,
    audio: usize,
    unbound_prefabs: Vec<String>,
    unbound_models: Vec<String>,
    unbound_sprites: Vec<String>,
    placeholder_sprites: Vec<String>,
    unreadable_sprites: Vec<String>,
    bound_placeholders: Vec<String>,
    real_sprites: Vec<String>,
    duplicate_audio: Vec<String>,
    short_audio: Vec<String>,
    procedural_models: Vec<String>,
    sfx: usize,
    music: usize,
}

fn read_art(
    project_root: &str,
    art_files: &[String],
    io: &dyn BuiltAsSpecifiedIo,
    guid_to_path: &Guids,
    bound_guids: &HashSet<String>,
    incomplete: &mut Vec<String>,
) -> Art {
    let path_to_guid: HashMap<&str, &str> = guid_to_path
        .pairs
        .iter()
        .map(|(guid, path)| (path.as_str(), guid.as_str()))
        .collect();
    let png = re!(r"\.png$", "iu");
    let mut art = Art::default();
    let mut hashes: HashMap<String, &str> = HashMap::new();
    for rel in art_files {
        let guid = path_to_guid.get(rel.as_str());
        let bound = guid.is_some_and(|g| bound_guids.contains(*g));
        let unbound = guid.is_some() && !bound;
        if guid.is_none() {
            // No .meta on disk: counted as inventory, never as unbound.
            incomplete.push(format!(
                "{rel} has no .meta sidecar — whether anything binds it is unmeasured"
            ));
        }
        if rel.ends_with(".prefab") {
            art.prefabs += 1;
            if unbound {
                art.unbound_prefabs.push(rel.clone());
            }
        } else if is_model(rel) {
            art.models += 1;
            if unbound {
                art.unbound_models.push(rel.clone());
            }
            if io.is_procedural_mesh(&join(&[project_root, rel])) {
                art.procedural_models.push(rel.clone());
            }
        } else if is_sprite(rel) {
            art.sprites += 1;
            if unbound {
                art.unbound_sprites.push(rel.clone());
            }
            // ONLY PNGs are classified: this decoder cannot read the other sprite formats.
            let grade = if png.test(rel).unwrap_or(false) {
                io.classify_png(&join(&[project_root, rel]))
            } else {
                PngGrade::Art
            };
            match grade {
                // NOT real art and not a placeholder either.
                PngGrade::Invalid => art.unreadable_sprites.push(rel.clone()),
                // The ones a shipped scene reaches go FIRST.
                PngGrade::Placeholder if bound => art.bound_placeholders.push(rel.clone()),
                PngGrade::Placeholder => art.placeholder_sprites.push(rel.clone()),
                PngGrade::Art => art.real_sprites.push(rel.clone()),
            }
        } else if is_audio(rel) {
            art.audio += 1;
            let clip = io.measure_audio_clip(&join(&[project_root, rel]));
            if let Some(hash) = clip.hash {
                match hashes.get(&hash) {
                    Some(twin) => art.duplicate_audio.push(format!("{rel} = {twin}")),
                    None => {
                        hashes.insert(hash, rel);
                    }
                }
            }
            if clip.seconds.is_some_and(|s| s < SHORT_AUDIO_SECONDS) {
                art.short_audio.push(rel.clone());
            }
            match clip.synthesis {
                Some(SynthesisKind::Sfx) => art.sfx += 1,
                Some(SynthesisKind::Music) => art.music += 1,
                None => {}
            }
        }
    }
    art
}

fn head(items: &[String], n: usize, separator: &str) -> String {
    items
        .iter()
        .take(n)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(separator)
}

fn disclose(
    project_root: &str,
    report: &BuiltAsSpecifiedReport,
    enabled: &[String],
    art: &Art,
) -> Vec<String> {
    let mut disclosures = Vec::new();
    let scaffolds: Vec<&SceneStructure> = report.scenes.iter().filter(|s| s.scaffolding).collect();
    let scaffolding = if scaffolds.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = scaffolds
            .iter()
            .take(4)
            .map(|s| basename(&s.scene))
            .collect();
        let more = if scaffolds.len() > 4 { ", …" } else { "" };
        format!(
            "; {} of them are test scaffolding ({}{more})",
            scaffolds.len(),
            names.join(", ")
        )
    };
    disclosures.push(format!(
        "{} scene{} enabled in Build Settings; entry scene (build index 0): {}{scaffolding}",
        enabled.len(),
        plural(enabled.len()),
        enabled.first().map_or("none", String::as_str)
    ));
    if let Some(entry) = enabled
        .first()
        .and_then(|first| report.scenes.iter().find(|s| s.scene == *first))
    {
        disclosures.push(format!(
            "The entry scene {} holds {}.",
            entry.scene,
            describe_scene_composition(entry)
        ));
    }
    disclosures.push(format!(
        "Shipped scenes PLACE {} renderer component{} ({} mesh, {} sprite), binding \
{} project material/mesh/sprite reference{} and {} Unity built-in one{}.",
        report.shipped_renderers,
        plural(report.shipped_renderers),
        report.shipped_mesh_renderers,
        report.shipped_sprite_renderers,
        report.shipped_project_refs,
        plural(report.shipped_project_refs),
        report.shipped_built_in_refs,
        plural(report.shipped_built_in_refs),
    ));
    if report.referenced_only_renderers > 0 {
        disclosures.push(format!(
            "A further {} renderer component(s) sit in prefabs the shipped scenes only REFERENCE (through config assets or serialized script fields) and never place — they reach the screen only if code instantiates them at runtime, which a file scan cannot verify.",
            report.referenced_only_renderers
        ));
    }
    disclosures.push(art_disclosure(project_root, report, art));
    disclosures.push(audio_disclosure(art));
    if !art.procedural_models.is_empty() {
        disclosures.push(format!(
            "{} of the {} models are PLACEHOLDER primitives written by unity_generate_mesh (e.g. {}).",
            art.procedural_models.len(),
            art.models,
            head(&art.procedural_models, 3, ", ")
        ));
    }
    if art.sfx + art.music > 0 {
        disclosures.push(format!(
            "{} of the {} audio clips are PROCEDURAL synthesis by unity_generate_audio ({} music loop(s), {} cue(s)) — stand-ins, not composed or recorded audio.",
            art.sfx + art.music,
            art.audio,
            art.music,
            art.sfx
        ));
    }
    disclosures.push(format!(
        "Sound, motion, effects in the shipped scenes: {} AudioSource(s) ({} with a project clip; \
{} of the {} clip(s) reachable from a shipped scene by any route), \
{} Animator(s) ({} with a controller; project holds {} controller(s), \
{} clip(s)), {} legacy Animation(s), {} ParticleSystem(s).",
        report.shipped_audio_sources,
        report.shipped_audio_sources_bound,
        report.reachable_audio_clips,
        art.audio,
        report.shipped_animators,
        report.shipped_animators_bound,
        report.animator_controllers,
        report.animation_clips,
        report.shipped_animations,
        report.shipped_particle_systems,
    ));
    let scripts = &report.primitive_scripts;
    if !scripts.is_empty() {
        let more = if scripts.len() > 5 {
            format!(", +{} more", scripts.len() - 5)
        } else {
            String::new()
        };
        disclosures.push(format!(
            "{} runtime script{} build geometry with CreatePrimitive/PrimitiveType: {}{more}",
            scripts.len(),
            plural(scripts.len()),
            head(scripts, 5, ", ")
        ));
    }
    disclosures
}

fn art_disclosure(project_root: &str, report: &BuiltAsSpecifiedReport, art: &Art) -> String {
    let unbound =
        report.unbound_prefabs.len() + report.unbound_models.len() + report.unbound_sprites.len();
    let mut out = format!(
        "Project art: {} prefabs, {} imported models, {} sprite textures — {unbound} of them ({} prefabs, {} models, {} sprites) are reached by no enabled scene.",
        art.prefabs,
        art.models,
        art.sprites,
        report.unbound_prefabs.len(),
        report.unbound_models.len(),
        report.unbound_sprites.len()
    );
    let placeholders = &report.placeholder_sprite_paths;
    if !placeholders.is_empty() {
        out += &format!(
            " {} of the {} sprite textures are placeholder-grade: their pixels are a flat shape ({PLACEHOLDER_GRADE_RULE}), not drawn art (e.g. {}).",
            placeholders.len(),
            art.sprites,
            head(placeholders, 3, ", ")
        );
        // What is already real, so a sprint does not redraw it.
        let real = &art.real_sprites;
        if !real.is_empty() {
            let newest = newest_first(project_root, real);
            let more = if real.len() > 6 { ", …" } else { "" };
            out += &format!(
                " {} are real art already (newest first: {}{more}).",
                real.len(),
                head(&newest, 6, ", ")
            );
        }
    }
    if !art.unreadable_sprites.is_empty() {
        out += &format!(
            " {} sprite texture(s) could not be READ as an image at all — empty, truncated or not a PNG (e.g. {}).",
            art.unreadable_sprites.len(),
            head(&art.unreadable_sprites, 3, ", ")
        );
    }
    out
}

fn audio_disclosure(art: &Art) -> String {
    let audio = art.audio;
    if audio == 0 {
        return "Project audio: no audio clips under Assets/ at all.".to_owned();
    }
    let duplicates = art.duplicate_audio.len();
    let mut out = format!(
        "Project audio: {audio} clip{}, {} distinct by content",
        plural(audio),
        audio - duplicates
    );
    if duplicates > 0 {
        out += &format!(
            " ({duplicates} byte-identical to another: {})",
            head(&art.duplicate_audio, 2, "; ")
        );
    }
    if !art.short_audio.is_empty() {
        out += &format!(
            "; {} shorter than {}s (e.g. {})",
            art.short_audio.len(),
            number_to_string(SHORT_AUDIO_SECONDS),
            head(&art.short_audio, 3, ", ")
        );
    }
    out + "."
}

/// What the play-through saw, in one disclosure.
fn runtime_disclosure(rt: &RuntimeSceneEvidence) -> String {
    let n = number_to_string;
    let primitives = if rt.primitive_meshes > 0.0 {
        let s = if rt.primitive_meshes == 1.0 { "" } else { "s" };
        format!(" ({} engine primitive{s})", n(rt.primitive_meshes))
    } else {
        String::new()
    };
    let list = |label: &str, items: &[String], cap: usize| {
        if items.is_empty() {
            return String::new();
        }
        let more = if items.len() > cap { ", …" } else { "" };
        format!("; {label}: {}{more}", head(items, cap, ", "))
    };
    format!(
        "At runtime (play-through of this sprint): {} world renderer(s) — {} sprite, {} mesh{primitives}{}{}; {} audio source(s), {} playing.",
        n(rt.world_renderers),
        n(rt.sprite_renderers),
        n(rt.mesh_renderers),
        list("sprites bound", &rt.sprites, 6),
        list("meshes", &rt.meshes, 4),
        n(rt.audio_sources),
        n(rt.audio_playing)
    )
}

/// What the shipped scenes render. `io` of `None` is the on-disk reader.
pub fn assess_built_as_specified(
    project_root: &str,
    io: Option<&dyn BuiltAsSpecifiedIo>,
    opts: &AssessOptions,
) -> Result<BuiltAsSpecifiedReport, JsError> {
    let walk_budget = opts.walk_budget.unwrap_or(ASSET_WALK_BUDGET);
    let budgeted = Budgeted(walk_budget);
    let io = io.unwrap_or(&budgeted);
    let assets_root = join(&[project_root, "Assets"]);
    if !io.exists(&assets_root) {
        return Ok(BuiltAsSpecifiedReport {
            incomplete: vec![
                "no Assets/ directory — the shipped scenes could not be measured".to_owned(),
            ],
            ..BuiltAsSpecifiedReport::default()
        });
    }

    let mut incomplete = Vec::new();
    let enabled = read_enabled_build_scenes(project_root, io)?;
    if enabled.is_empty() {
        incomplete.push(
            "ProjectSettings/EditorBuildSettings.asset lists no ENABLED scene — there is no shipped scene to measure".to_owned(),
        );
    }

    // One walk, reused by every rule below.
    let files: Vec<String> = io
        .list_files(&assets_root, Some(&is_measured_file))
        .iter()
        .map(|f| relative(project_root, f))
        .collect();
    if last_walk_visit_cap_hit() {
        incomplete.push(format!(
            "the Assets/ scene-and-script walk stopped after visiting {WALK_VISIT_CAP} entries — directories beyond that were not read, so art may be reported as unbound when it is not"
        ));
    }
    if files.len() >= walk_budget {
        incomplete.push(format!(
            "the Assets/ scene-and-script walk returned its maximum of {walk_budget} files — guids, prefabs and scripts beyond that were not read, so art may be reported as unbound when it is not"
        ));
    }

    // Assets a scene reaches WITHOUT a guid: Resources/ and Addressables.
    let mut implicitly_reachable = Vec::new();
    // guid → project-relative path, from the .meta sidecars Unity writes.
    let mut guid_to_path = Guids::default();
    let meta_guid = re!(r"^guid:\s*([0-9a-f]{32})\s*$", "m");
    for rel in &files {
        let Some(asset) = rel.strip_suffix(".meta") else {
            continue;
        };
        let Ok(text) = io.read_file(&join(&[project_root, rel])) else {
            continue;
        };
        // A RangeError of the match is inside the original's `try`.
        let Ok(Some(guid)) = meta_guid.group(&text) else {
            continue;
        };
        // A sidecar whose ASSET IS GONE resolves to nothing.
        if !io.exists(&join(&[project_root, asset])) {
            continue;
        }
        guid_to_path.set(guid, asset.to_owned());
    }
    let resources = re!(r"(^|\/)Resources\/", "");
    for (guid, path) in &guid_to_path.pairs {
        if resources.test(path)? {
            implicitly_reachable.push(guid.clone());
        }
    }
    let addressable = re!(r"^Assets\/AddressableAssetsData\/.*\.asset$", "i");
    for rel in &files {
        if !addressable.test(rel)? {
            continue;
        }
        match io
            .read_file(&join(&[project_root, rel]))
            .ok()
            .and_then(|text| collect_guids(&text).ok())
        {
            Some(guids) => implicitly_reachable.extend(guids),
            None => incomplete.push(format!("{rel} (Addressables data) could not be read")),
        }
    }

    // What the project's own code does at runtime, read BEFORE the scenes.
    let code = read_code(project_root, &files, io)?;

    // Per-scene structure, prefabs followed by guid.
    let mut measure = Measure {
        project_root,
        io,
        file_set: files.iter().map(String::as_str).collect(),
        guid_to_path: &guid_to_path,
        implicitly_reachable: &implicitly_reachable,
        video_script_control: code.video_script_control,
        bound_guids: HashSet::new(),
        incomplete,
    };
    let mut scenes = Vec::new();
    for scene_path in &enabled {
        scenes.extend(measure.scene(scene_path)?);
    }
    let Measure {
        bound_guids,
        mut incomplete,
        ..
    } = measure;

    // Art inventory and what nothing binds.
    let mut art_files = Vec::new();
    for f in io.list_files(&assets_root, Some(&is_art_file)) {
        let rel = relative(project_root, &f);
        // A fixture under Tests/ or Editor/ is not the game's unshipped art.
        if !is_test_or_editor_path(&rel)? {
            art_files.push(rel);
        }
    }
    if last_walk_visit_cap_hit() {
        incomplete.push(format!(
            "the art walk stopped after visiting {WALK_VISIT_CAP} entries — the art inventory and the unbound lists are partial"
        ));
    }
    if art_files.len() >= walk_budget {
        incomplete.push(format!(
            "the art walk returned its maximum of {walk_budget} files — the art inventory and the unbound lists are partial"
        ));
    }
    let art = read_art(
        project_root,
        &art_files,
        io,
        &guid_to_path,
        &bound_guids,
        &mut incomplete,
    );

    let shipped_scenes: Vec<SceneStructure> = scenes
        .iter()
        .filter(|s| !s.scaffolding && !s.missing)
        .cloned()
        .collect();
    let sum = |pick: fn(&SceneStructure) -> usize| shipped_scenes.iter().map(pick).sum::<usize>();
    let art_total = art.prefabs + art.models + art.sprites;
    let unbound_total =
        art.unbound_prefabs.len() + art.unbound_models.len() + art.unbound_sprites.len();
    let count_files = |pattern: crate::re::Pattern| -> Result<usize, JsError> {
        let mut n = 0;
        for rel in &files {
            if pattern.test(rel)? && !is_test_or_editor_path(rel)? {
                n += 1;
            }
        }
        Ok(n)
    };
    let synthesized = art.sfx + art.music;
    let mut report = BuiltAsSpecifiedReport {
        measured: true,
        shipped_renderers: sum(|s| s.renderers_in_scene + s.renderers_in_placed_prefabs),
        shipped_world_renderers: sum(|s| s.world_renderers_shipped),
        referenced_only_renderers: sum(|s| s.renderers_in_referenced_prefabs),
        shipped_project_refs: sum(|s| s.project_refs),
        shipped_built_in_refs: sum(|s| s.built_in_refs),
        shipped_mesh_renderers: sum(|s| s.mesh_renderers),
        shipped_sprite_renderers: sum(|s| s.sprite_renderers),
        shipped_audio_sources: sum(|s| s.audio_sources),
        shipped_audio_sources_bound: sum(|s| s.audio_sources_bound),
        shipped_animators: sum(|s| s.animators),
        shipped_animators_bound: sum(|s| s.animators_bound),
        shipped_animations: sum(|s| s.animations),
        shipped_particle_systems: sum(|s| s.particle_systems),
        reachable_audio_clips: bound_guids
            .iter()
            .filter(|g| guid_to_path.get(g).is_some_and(is_audio))
            .count(),
        animator_controllers: count_files(re!(r"\.controller$", "iu"))?,
        animation_clips: count_files(re!(r"\.anim$", "iu"))?,
        art_inventory: ArtInventory {
            prefabs: art.prefabs,
            models: art.models,
            sprites: art.sprites,
            placeholder_sprites: art.bound_placeholders.len() + art.placeholder_sprites.len(),
            audio: art.audio,
            duplicate_audio: art.duplicate_audio.len(),
            short_audio: art.short_audio.len(),
            // Present only when a marked file was found.
            procedural_models: (!art.procedural_models.is_empty())
                .then_some(art.procedural_models.len()),
            synthesized_audio: (synthesized > 0).then_some(synthesized),
            synthesized_music: (synthesized > 0).then_some(art.music),
        },
        unbound_prefabs: art.unbound_prefabs.clone(),
        unbound_models: art.unbound_models.clone(),
        unbound_sprites: art.unbound_sprites.clone(),
        placeholder_sprite_paths: art
            .bound_placeholders
            .iter()
            .chain(&art.placeholder_sprites)
            .cloned()
            .collect(),
        bound_placeholder_sprites: art.bound_placeholders.len(),
        primitive_scripts: code.primitive_scripts,
        primitive_call_sites: code.primitive_call_sites,
        refusal: None,
        disclosures: Vec::new(),
        incomplete,
        scenes,
        shipped_scenes: Vec::new(),
    };
    report.shipped_scenes = shipped_scenes;

    let mut disclosures = disclose(project_root, &report, &enabled, &art);

    // Refusal: only the strong, unambiguous case.
    let art_direction = opts.art_direction.as_deref();
    let art_refusal = |report: &BuiltAsSpecifiedReport| -> Result<Option<String>, JsError> {
        match placeholder_art_refusal(report, art_direction)? {
            Some(refusal) => Ok(Some(refusal)),
            None => procedural_mesh_refusal(
                art.models,
                &art.procedural_models,
                MeshRefusalContext {
                    art_direction,
                    unused: &art.unbound_models,
                    real_sprites: art.real_sprites.len(),
                },
            ),
        }
    };
    let totals = Totals {
        art_total,
        unbound_total,
        entry_scene: enabled.first().map(String::as_str),
    };
    let mut refusal = match structural_refusal(&report, &totals) {
        Some(refusal) => Some(refusal),
        None => art_refusal(&report)?,
    };
    // RUNTIME OVER THE FILE SCAN: a play-through that saw world renderers bound to real sprites
    // or meshes is the stronger fact.
    if let Some(rt) = &opts.runtime {
        #[allow(clippy::cast_precision_loss)] // counts of names
        let real_art =
            rt.sprites.len() as f64 + (rt.meshes.len() as f64 - rt.primitive_meshes).max(0.0);
        disclosures.push(runtime_disclosure(rt));
        if refusal
            .as_ref()
            .is_some_and(|r| r.contains("render NOTHING"))
            && rt.world_renderers > 0.0
            && real_art > 0.0
        {
            disclosures.push(format!(
                "The static scan found no world renderer in the shipped scene files, but the play-through saw {} at runtime binding {} real sprite/mesh name(s) — the world is instantiated by code. The static refusal is withdrawn on that evidence.",
                number_to_string(rt.world_renderers),
                number_to_string(real_art)
            ));
            refusal = art_refusal(&report)?; // the art's own verdict still stands
        }
    }
    if refusal.is_none() && art_total == 0 {
        disclosures.push(
            "The project holds no prefabs, imported models or sprite textures at all — there is nothing to bind, so no structural claim about unbound art is possible.".to_owned(),
        );
    }
    report.disclosures = disclosures;
    report.refusal = refusal;
    Ok(report)
}

/// The reader of [`assess_built_as_specified_async`]: what was read ahead, and the disk for the
/// rest.
struct ReadAhead {
    snapshot: TreeSnapshot,
    walk_budget: usize,
    texts: Rc<RefCell<HashMap<String, String>>>,
    png_grades: HashMap<String, PngGrade>,
    clips: HashMap<String, AudioClipMeasure>,
    primitives: HashMap<String, bool>,
}

impl SceneWiringIo for ReadAhead {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        let walked = self.snapshot.replay(
            dir,
            matches,
            ReplayOptions {
                budget: self.walk_budget,
                visit_cap: WALK_VISIT_CAP,
                follow_links: true,
            },
        );
        set_last_walk_visit_cap_hit(walked.visit_cap_hit);
        walked.files
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        match self.texts.borrow().get(path) {
            Some(text) => Ok(text.clone()),
            None => read_utf8(path),
        }
    }

    fn exists(&self, path: &str) -> bool {
        exists(path)
    }
}

impl BuiltAsSpecifiedIo for ReadAhead {
    fn classify_png(&self, p: &str) -> PngGrade {
        self.png_grades
            .get(p)
            .copied()
            .unwrap_or_else(|| classify_png(p))
    }

    fn measure_audio_clip(&self, p: &str) -> AudioClipMeasure {
        self.clips
            .get(p)
            .cloned()
            .unwrap_or_else(|| measure_audio_clip(p))
    }

    fn is_procedural_mesh(&self, p: &str) -> bool {
        self.primitives
            .get(p)
            .copied()
            .unwrap_or_else(|| is_procedural_mesh_file(p))
    }
}

/// [`assess_built_as_specified`], with its disk work awaited first. The report is the same one.
pub async fn assess_built_as_specified_async(
    project_root: String,
    opts: AssessOptions,
) -> Result<BuiltAsSpecifiedReport, JsError> {
    let assets_root = join(&[&project_root, "Assets"]);
    // `await fsp.access(assetsRoot)`.
    if fs_call(std::fs::metadata(&assets_root)).await.is_err() {
        // Nothing to walk; the synchronous call reports the missing folder.
        return assess_built_as_specified(&project_root, None, &opts);
    }
    let walk_budget = opts.walk_budget.unwrap_or(ASSET_WALK_BUDGET);
    let snapshot = sb_rt::start(snapshot_tree(assets_root.clone(), WALK_VISIT_CAP)).await;
    let mut io = ReadAhead {
        snapshot,
        walk_budget,
        texts: Rc::default(),
        png_grades: HashMap::new(),
        clips: HashMap::new(),
        primitives: HashMap::new(),
    };
    let rel_of = |file: &str| relative(&project_root, file);

    let mut bulk = Vec::new();
    for f in io.list_files(&assets_root, Some(&is_measured_file)) {
        if f.ends_with(".meta") || (f.ends_with(".cs") && is_runtime_script(&rel_of(&f))?) {
            bulk.push(f);
        }
    }
    let texts = io.texts.clone();
    sb_rt::start(for_each_file_text(
        bulk,
        move |file, text| {
            if let Some(text) = text {
                texts.borrow_mut().insert(file.to_owned(), text);
            }
        },
        READ_CONCURRENCY,
    ))
    .await;

    let mut art = Vec::new();
    for f in io.list_files(&assets_root, Some(&is_art_file)) {
        if !is_test_or_editor_path(&rel_of(&f))? {
            art.push(f);
        }
    }
    let png_name = re!(r"\.png$", "iu");
    let obj_name = re!(r"\.obj$", "iu");
    for file in art {
        let png = png_name.test(&file)?;
        if obj_name.test(&file)? {
            let primitive = sb_rt::start({
                let file = file.clone();
                async move { is_procedural_mesh_file_async(&file).await }
            })
            .await;
            io.primitives.insert(file.clone(), primitive);
        }
        if !png && !is_audio(&file) {
            continue;
        }
        let Ok(bytes) = fs_call(std::fs::read(&file)).await else {
            if png {
                io.png_grades.insert(file, PngGrade::Invalid);
            } else {
                io.clips.insert(file, AudioClipMeasure::default());
            }
            continue;
        };
        if png {
            io.png_grades.insert(file, classify_png_bytes(&bytes));
        } else {
            io.clips.insert(file, measure_audio_bytes(&bytes));
        }
    }

    assess_built_as_specified(&project_root, Some(&io), &opts)
}
