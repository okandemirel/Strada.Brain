//! What one scene or prefab file's own components add up to.

use std::collections::{HashMap, HashSet};

use sb_js::{JsError, trim};

use crate::re::group;

use super::unity_yaml::{
    ReferenceSource, UnityDocument, UnityRef, classify_ref, describe_built_in, parse_ref,
    parse_unity_documents,
};

/// Component classes that put pixels on screen.
const RENDERER_CLASSES: [&str; 11] = [
    "MeshRenderer",
    "SkinnedMeshRenderer",
    "SpriteRenderer",
    "ParticleSystemRenderer",
    "LineRenderer",
    "TrailRenderer",
    "TilemapRenderer",
    "SpriteShapeRenderer",
    "CanvasRenderer",
    "VideoPlayer",
    "Terrain",
];

/// Renderers that draw UI or video, not the game world.
const NON_WORLD_RENDERER_CLASSES: [&str; 2] = ["CanvasRenderer", "VideoPlayer"];

/// Renderer classes that draw actual 3D geometry.
const MESH_RENDERER_CLASSES: [&str; 2] = ["MeshRenderer", "SkinnedMeshRenderer"];

/// A `Set` that keeps the order its items came in.
#[derive(Default)]
pub(crate) struct OrderedSet {
    pub(crate) items: Vec<String>,
    seen: HashSet<String>,
}

impl OrderedSet {
    pub(crate) fn add(&mut self, item: &str) {
        if self.seen.insert(item.to_owned()) {
            self.items.push(item.to_owned());
        }
    }
}

#[derive(Default)]
pub(crate) struct Tally {
    pub(crate) renderers: usize,
    /// Renderers that draw the world: everything but UI canvas and video.
    pub(crate) world_renderers: usize,
    pub(crate) mesh_renderers: usize,
    pub(crate) sprite_renderers: usize,
    pub(crate) project_refs: usize,
    pub(crate) built_in_refs: usize,
    pub(crate) built_in_ids: OrderedSet,
    /// guids of project assets a renderer or `MeshFilter` actually binds.
    pub(crate) ref_guids: OrderedSet,
    /// `m_SourcePrefab` guids: prefabs PLACED in this file.
    pub(crate) prefab_guids: OrderedSet,
    pub(crate) cameras_orthographic: usize,
    pub(crate) cameras_perspective: usize,
    /// `GameObject` documents in THIS file.
    pub(crate) game_objects: usize,
    /// `PrefabInstance` documents in THIS file.
    pub(crate) prefab_instances: usize,
    /// Distinct `MonoBehaviour` class names, read off `m_EditorClassIdentifier`.
    pub(crate) scripts: OrderedSet,
    pub(crate) audio_sources: usize,
    /// `AudioSources` whose `m_audioClip` points at a project asset.
    pub(crate) audio_sources_with_clip: usize,
    pub(crate) animators: usize,
    /// Animators whose `m_Controller` points at a project asset.
    pub(crate) animators_with_controller: usize,
    /// Legacy Animation components.
    pub(crate) animations: usize,
    pub(crate) particle_systems: usize,
}

/// Count one scene or prefab file's own components. Material lists are read as lists, so an
/// empty list counts as zero references.
pub(crate) fn scan_unity_file(
    text: &str,
    tally: &mut Tally,
    video_script_control: bool,
) -> Result<(), JsError> {
    let docs = parse_unity_documents(text)?;
    // GameObjects the scene ships switched OFF.
    let inactive_objects = inactive_in_hierarchy(&docs)?;
    for doc in &docs {
        let class = doc.class_name.as_str();
        let is_renderer = RENDERER_CLASSES.contains(&class);
        if is_renderer {
            tally.renderers += 1;
            if !NON_WORLD_RENDERER_CLASSES.contains(&class) {
                tally.world_renderers += 1;
            }
            if MESH_RENDERER_CLASSES.contains(&class) {
                tally.mesh_renderers += 1;
            }
            if class == "SpriteRenderer" {
                tally.sprite_renderers += 1;
            }
        }
        match class {
            "GameObject" => tally.game_objects += 1,
            "PrefabInstance" => tally.prefab_instances += 1,
            "AudioSource" => tally.audio_sources += 1,
            "Animator" => tally.animators += 1,
            "Animation" => tally.animations += 1,
            "ParticleSystem" => tally.particle_systems += 1,
            _ => {}
        }
        let wants_refs = is_renderer || class == "MeshFilter";
        let mut in_tile_list = false;
        let mut override_path: Option<String> = None;
        let mut in_material_list = false;
        for line in &doc.lines {
            if class == "Tilemap" {
                // Only the document's own keys (two-space indent) open or close a list.
                if let Some(key) = re!(r"^  ([A-Za-z_][A-Za-z0-9_]*):", "").group(line)? {
                    in_tile_list = key == "m_TileSpriteArray" || key == "m_TileAssetArray";
                }
                if in_tile_list
                    && let Some(r) = parse_ref(line)?
                    && r.guid.is_some()
                {
                    record_ref(&r, tally);
                }
                continue;
            }
            // Per-instance overrides of m_Sprite / m_Mesh / m_Materials.
            if class == "PrefabInstance" {
                if let Some(path) = re!(r"^\s*-?\s*propertyPath:\s*(\S+)\s*$", "").group(line)? {
                    override_path = Some(path);
                } else if let Some(path) = &override_path
                    && re!(r"^\s*objectReference:", "").test(line)?
                {
                    if re!(r"^(?:m_Sprite|m_Mesh|m_Materials\.Array\.data\[\d+\])$", "")
                        .test(path)?
                        && let Some(r) = parse_ref(line)?
                    {
                        record_ref(&r, tally);
                    }
                    override_path = None;
                }
            }
            if let Some(keyed) = re!(r"^\s*([A-Za-z_][A-Za-z0-9_]*):(.*)$", "").exec(line)? {
                let key = group(&keyed, 1).unwrap_or_default();
                let rest = group(&keyed, 2).unwrap_or_default();
                let key = key.as_str();
                in_material_list = wants_refs && key == "m_Materials" && trim(&rest).is_empty();
                if class == "AudioSource" && key == "m_audioClip" && binds_project_asset(&rest)? {
                    tally.audio_sources_with_clip += 1;
                }
                if class == "Animator" && key == "m_Controller" && binds_project_asset(&rest)? {
                    tally.animators_with_controller += 1;
                }
                if class == "Camera" && key == "orthographic" {
                    match trim(&rest) {
                        "1" => tally.cameras_orthographic += 1,
                        "0" => tally.cameras_perspective += 1,
                        _ => {}
                    }
                }
                if class == "MonoBehaviour" && key == "m_EditorClassIdentifier" {
                    // "Assembly::Namespace.Class" → "Class"; an empty name is dropped.
                    let last = trim(&rest).rsplit("::").next().unwrap_or("");
                    let short = last.rsplit('.').next().unwrap_or("");
                    if !short.is_empty() {
                        tally.scripts.add(short);
                    }
                }
                if class == "PrefabInstance"
                    && key == "m_SourcePrefab"
                    && let Some(r) = parse_ref(&rest)?
                    && classify_ref(&r) == ReferenceSource::Project
                    && let Some(guid) = &r.guid
                {
                    tally.prefab_guids.add(guid);
                }
                if wants_refs
                    && (key == "m_Sprite" || key == "m_Mesh")
                    && let Some(r) = parse_ref(&rest)?
                {
                    record_ref(&r, tally);
                }
                if class == "Terrain"
                    && key == "m_TerrainData"
                    && let Some(r) = parse_ref(&rest)?
                {
                    record_ref(&r, tally);
                }
                // UI Image and friends.
                if class == "MonoBehaviour"
                    && key == "m_Sprite"
                    && let Some(r) = parse_ref(&rest)?
                    && r.guid.is_some()
                {
                    record_ref(&r, tally);
                }
                // A VideoPlayer's clip, switched on in the scene or by the game's own code.
                if class == "VideoPlayer"
                    && key == "m_VideoClip"
                    && (component_draws(doc, &inactive_objects)? || video_script_control)
                    && let Some(r) = parse_ref(&rest)?
                    && r.guid.is_some()
                {
                    record_ref(&r, tally);
                }
                continue;
            }
            if in_material_list && re!(r"^\s*-\s*\{fileID:", "").test(line)? {
                if let Some(r) = parse_ref(line)? {
                    record_ref(&r, tally);
                }
                continue;
            }
            // A non-keyed, non-list line ends the material list block.
            if !trim(line).is_empty() {
                in_material_list = false;
            }
        }
    }
    Ok(())
}

fn binds_project_asset(value: &str) -> Result<bool, JsError> {
    Ok(parse_ref(value)?
        .is_some_and(|r| r.guid.is_some() && classify_ref(&r) == ReferenceSource::Project))
}

/// `GameObjects` that are off in the SHIPPED HIERARCHY: switched off themselves, or parented
/// under something that is.
fn inactive_in_hierarchy(docs: &[UnityDocument]) -> Result<HashSet<String>, JsError> {
    let inactive = re!(r"^\s*m_IsActive:\s*0\s*$", "");
    let mut self_inactive = HashSet::new();
    for d in docs {
        let Some(id) = d.file_id.as_ref().filter(|_| d.class_name == "GameObject") else {
            continue;
        };
        for l in &d.lines {
            if inactive.test(l)? {
                self_inactive.insert(id.clone());
                break;
            }
        }
    }
    // A Transform names its own GameObject (m_GameObject) and its parent Transform (m_Father).
    let mut object_of_transform: Vec<(String, String)> = Vec::new();
    let mut transform_at: HashMap<String, usize> = HashMap::new();
    let mut father_of_transform = HashMap::new();
    for d in docs {
        if d.class_name != "Transform" && d.class_name != "RectTransform" {
            continue;
        }
        let Some(id) = &d.file_id else { continue };
        for line in &d.lines {
            if let Some(owner) = re!(r"^\s*m_GameObject:\s*\{fileID:\s*(\d+)\}", "").group(line)? {
                match transform_at
                    .get(id)
                    .and_then(|&i| object_of_transform.get_mut(i))
                {
                    Some(slot) => slot.1 = owner,
                    None => {
                        transform_at.insert(id.clone(), object_of_transform.len());
                        object_of_transform.push((id.clone(), owner));
                    }
                }
            }
            if let Some(father) = re!(r"^\s*m_Father:\s*\{fileID:\s*(\d+)\}", "").group(line)?
                && father != "0"
            {
                father_of_transform.insert(id.clone(), father);
            }
        }
    }
    let mut transform_of_object = HashMap::new();
    for (transform, object) in &object_of_transform {
        transform_of_object.insert(object, transform);
    }
    let object_of: HashMap<&String, &String> =
        object_of_transform.iter().map(|(t, o)| (t, o)).collect();

    let mut off = self_inactive.clone();
    for (_, object) in &object_of_transform {
        if off.contains(object) {
            continue;
        }
        let mut seen = HashSet::new();
        let mut transform = transform_of_object.get(object).copied();
        while let Some(current) = transform {
            if !seen.insert(current) {
                break;
            }
            let Some(father) = father_of_transform.get(current) else {
                break;
            };
            if object_of
                .get(father)
                .is_some_and(|parent| self_inactive.contains(*parent))
            {
                off.insert(object.clone());
                break;
            }
            transform = Some(father);
        }
    }
    Ok(off)
}

/// Is this component on at runtime? Its own `m_Enabled` and its `GameObject`'s place in the
/// hierarchy both have to say so.
fn component_draws(
    doc: &UnityDocument,
    inactive_objects: &HashSet<String>,
) -> Result<bool, JsError> {
    for l in &doc.lines {
        if re!(r"^\s*m_Enabled:\s*0\s*$", "").test(l)? {
            return Ok(false);
        }
    }
    for l in &doc.lines {
        if let Some(owner) = re!(r"^\s*m_GameObject:\s*\{fileID:\s*(\d+)\}", "").group(l)? {
            return Ok(!inactive_objects.contains(&owner));
        }
    }
    Ok(true)
}

pub(crate) fn merge_tally(into: &mut Tally, from: &Tally) {
    into.renderers += from.renderers;
    into.world_renderers += from.world_renderers;
    into.mesh_renderers += from.mesh_renderers;
    into.sprite_renderers += from.sprite_renderers;
    into.project_refs += from.project_refs;
    into.built_in_refs += from.built_in_refs;
    for id in &from.built_in_ids.items {
        into.built_in_ids.add(id);
    }
    for g in &from.ref_guids.items {
        into.ref_guids.add(g);
    }
    into.cameras_orthographic += from.cameras_orthographic;
    into.cameras_perspective += from.cameras_perspective;
    into.audio_sources += from.audio_sources;
    into.audio_sources_with_clip += from.audio_sources_with_clip;
    into.animators += from.animators;
    into.animators_with_controller += from.animators_with_controller;
    into.animations += from.animations;
    into.particle_systems += from.particle_systems;
}

fn record_ref(reference: &UnityRef, tally: &mut Tally) {
    match classify_ref(reference) {
        ReferenceSource::Project => {
            tally.project_refs += 1;
            if let Some(guid) = &reference.guid {
                tally.ref_guids.add(guid);
            }
        }
        ReferenceSource::BuiltIn => {
            tally.built_in_refs += 1;
            tally.built_in_ids.add(&describe_built_in(reference));
        }
        ReferenceSource::None => {}
    }
}
