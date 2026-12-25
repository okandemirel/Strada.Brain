//! The scenes a build opens, and the guids a text asset mentions.

use sb_js::{JsError, to_lower_case};

use crate::re::group;
use crate::text::{join, split_lines};
use crate::unity::project_fs::SceneWiringIo;

use super::unity_yaml::is_built_in_guid;

/// Enabled scene paths in build order. Index 0 is the entry scene.
pub fn read_enabled_build_scenes(
    project_root: &str,
    io: &(impl SceneWiringIo + ?Sized),
) -> Result<Vec<String>, JsError> {
    let path = join(&[project_root, "ProjectSettings", "EditorBuildSettings.asset"]);
    if !io.exists(&path) {
        return Ok(Vec::new());
    }
    let Ok(text) = io.read_file(&path) else {
        return Ok(Vec::new());
    };
    let mut scenes = Vec::new();
    let mut enabled = false;
    for line in split_lines(&text) {
        if let Some(flag) = re!(r"^\s*-\s*enabled:\s*(\d)\s*$", "").group(line)? {
            enabled = flag == "1";
            continue;
        }
        if let Some(path) = re!(r"^\s*path:\s*(\S.*?)\s*$", "").group(line)?
            && enabled
        {
            scenes.push(path);
        }
    }
    Ok(scenes)
}

/// Scenes that exist to verify something, not to be played: Unity's `InitTestScene<guid>`, and
/// anything under a Tests/ or Editor/ folder. Deliberately not a name list.
pub fn is_scaffolding_scene(scene_path: &str) -> Result<bool, JsError> {
    let norm = scene_path.replace('\\', "/");
    Ok(
        re!(r"(^|\/)InitTestScene[^/]*\.unity$", "i").test(&norm)?
            || is_test_or_editor_path(&norm)?,
    )
}

pub(crate) fn is_test_or_editor_path(path: &str) -> Result<bool, JsError> {
    re!(r"(^|\/)(Tests?|Editor)\/", "i").test(path)
}

/// Every guid a Unity text asset mentions.
pub(crate) fn collect_guids(text: &str) -> Result<Vec<String>, JsError> {
    Ok(re!(r"guid:\s*([0-9a-f]{32})", "giu")
        .all(text)?
        .iter()
        .map(|m| to_lower_case(&group(m, 1).unwrap_or_default()))
        .filter(|guid| !is_built_in_guid(guid))
        .collect())
}
