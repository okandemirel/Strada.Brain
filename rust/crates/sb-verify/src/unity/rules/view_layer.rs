//! `assessViewLayer`: whether a run that built a game built anything that renders.

use std::collections::HashSet;

use sb_codeintel::agents::autonomy::csharp_source::{is_vendor_path, strip_cs_comments};
use sb_js::JsError;

use crate::re::group;
use crate::text::join;
use crate::unity::project_fs::{DefaultSceneIo, SceneWiringIo};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewLayerAssessment {
    pub has_views: bool,
    pub prefab_count: usize,
    pub script_count: usize,
    /// Scenes that hold no Camera. Without one, nothing is drawn at all.
    pub camersless_scenes: Vec<String>,
}

/// Strada.Core's own bridge from simulation to scene, plus Unity's base class.
const VIEW_MARKERS: [&str; 10] = [
    ": MonoBehaviour",
    "EntityView",
    "EntityMediator",
    "MediatorRegistry",
    "ViewRegistry",
    "ViewSyncRunner",
    "IViewPool",
    ": View\n",
    ": View ",
    "IView",
];

// Vendor code under Assets/Plugins is not the run's to answer for.
fn is_render_file(f: &str) -> bool {
    re!(r"\.(?:prefab|cs|unity)$", "iu")
        .test(f)
        .unwrap_or(false)
        && !is_vendor_path(f)
}

/// The text with comments removed and literals emptied; `None` where that throws.
pub(crate) fn code_of(io: &dyn SceneWiringIo, file: &str) -> Option<String> {
    let text = io.read_file(file).ok()?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let stripped = strip_cs_comments(&units, true).ok()?;
    Some(stripped.to_string_lossy())
}

pub fn assess_view_layer(
    project_path: &str,
    io: Option<&dyn SceneWiringIo>,
) -> Result<Option<ViewLayerAssessment>, JsError> {
    let io = io.unwrap_or(&DefaultSceneIo);
    let assets = join(&[project_path, "Assets"]);
    if !io.exists(&assets) {
        return Ok(None);
    }

    // Filtered inside the walk, not sliced after it; the post-filter stays for an injected io
    // that ignores `matches`.
    let mut files = io.list_files(&assets, Some(&is_render_file));
    files.retain(|f| is_render_file(f));
    let prefabs: Vec<&String> = files.iter().filter(|f| f.ends_with(".prefab")).collect();
    let tests = re!(r"[/\\]Tests?[/\\]", "u");
    let mut scripts = Vec::new();
    for f in &files {
        if f.ends_with(".cs") && !tests.test(f)? {
            scripts.push(f);
        }
    }
    if prefabs.is_empty() || scripts.is_empty() {
        return Ok(None);
    }

    let view_scripts = scripts
        .iter()
        .filter_map(|script| code_of(io, script))
        .filter(|text| VIEW_MARKERS.iter().any(|marker| text.contains(marker)))
        .count();

    // A scene with no camera renders nothing, whatever else is right.
    let mut cameraless = Vec::new();
    let mut camera_prefabs: Option<HashSet<String>> = None;
    let camera = re!(r"^Camera:", "mu");
    for scene in files.iter().filter(|f| f.ends_with(".unity")) {
        let Ok(text) = io.read_file(scene) else {
            continue;
        };
        if camera.test(&text)? {
            continue;
        }
        // A camera placed as a prefab instance lives in the prefab's file.
        let known = match &camera_prefabs {
            Some(known) => known,
            None => camera_prefabs.insert(camera_prefab_guids(&prefabs, io)?),
        };
        if instanced_prefab_guids(&text)?
            .iter()
            .any(|guid| known.contains(guid))
        {
            continue;
        }
        // The listing holds native paths: cut at either separator.
        let cut = scene.rfind(['/', '\\']).map_or(0, |i| i + 1);
        cameraless.push(scene.get(cut..).unwrap_or_default().to_owned());
    }

    Ok(Some(ViewLayerAssessment {
        has_views: view_scripts > 0,
        prefab_count: prefabs.len(),
        script_count: scripts.len(),
        camersless_scenes: cameraless,
    }))
}

/// Guids of the prefabs a scene instantiates (its `PrefabInstance` documents).
fn instanced_prefab_guids(scene_text: &str) -> Result<Vec<String>, JsError> {
    Ok(
        re!(r"m_SourcePrefab:\s*\{[^}]*guid:\s*([0-9a-f]{32})", "gu")
            .all(scene_text)?
            .iter()
            .filter_map(|m| group(m, 1))
            .collect(),
    )
}

/// Guids of the prefabs that carry a Camera component.
fn camera_prefab_guids(
    prefabs: &[&String],
    io: &dyn SceneWiringIo,
) -> Result<HashSet<String>, JsError> {
    let mut guids = HashSet::new();
    for prefab in prefabs {
        // Unreadable prefab or meta: no evidence of a camera.
        let found = || -> Option<String> {
            let text = io.read_file(prefab).ok()?;
            if !re!(r"^Camera:", "mu").test(&text).ok()? {
                return None;
            }
            let meta = io.read_file(&format!("{prefab}.meta")).ok()?;
            re!(r"^guid:\s*([0-9a-f]{32})\s*$", "mu")
                .group(&meta)
                .ok()?
        };
        if let Some(guid) = found() {
            guids.insert(guid);
        }
    }
    Ok(guids)
}
