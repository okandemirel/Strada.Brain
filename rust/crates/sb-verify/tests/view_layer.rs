//! `src/agents/autonomy/view-layer.test.ts`

use std::fs;

use sb_replay::TempDir;
use sb_verify::agents::autonomy::scene_wiring::{
    Matcher, SceneWiringIo, ViewLayerAssessment, assess_framework_bypass, assess_view_layer,
};

#[test]
fn an_imported_pack_does_not_hide_the_missing_camera_or_the_reimplementation() {
    let root = TempDir::new().expect("tmp");
    let module = root.join("Assets/Modules/Observatory");
    fs::create_dir_all(format!("{module}/Prefabs")).expect("mkdir");
    fs::write(
        format!("{module}/TelescopeService.cs"),
        format!(
            "public class TelescopeService {{ {}}}",
            "public event System.Action Changed; ".repeat(6)
        ),
    )
    .expect("write");
    fs::write(format!("{module}/Prefabs/Lens.prefab"), "SpriteRenderer:").expect("write");
    fs::create_dir_all(root.join("Assets/Scenes")).expect("mkdir");
    fs::write(
        root.join("Assets/Scenes/Dome.unity"),
        "GameObject:\nTransform:",
    )
    .expect("write");
    let textures = root.join("Assets/ZZThirdParty/BigPack/Textures");
    fs::create_dir_all(&textures).expect("mkdir");
    for i in 0..2500 {
        fs::write(format!("{textures}/t{i}.png"), "p").expect("write");
        fs::write(format!("{textures}/t{i}.png.meta"), "guid: 0").expect("write");
    }

    let views = assess_view_layer(&root.path(), None)
        .expect("views")
        .expect("assessed");
    assert_eq!(views.camersless_scenes, ["Dome.unity"]);
    assert!(!views.has_views);
    let bypass = assess_framework_bypass(&root.path(), None, None).expect("bypass");
    assert!(bypass.iter().any(|b| b.what == "hand-rolled C# events"));
}

struct Fake(Vec<(&'static str, &'static str)>);

impl SceneWiringIo for Fake {
    fn list_files(&self, _dir: &str, _matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.0.iter().map(|(k, _)| (*k).to_owned()).collect()
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        Ok(self
            .0
            .iter()
            .find(|(k, _)| *k == path)
            .map_or_else(String::new, |(_, v)| (*v).to_owned()))
    }

    fn exists(&self, _path: &str) -> bool {
        true
    }
}

fn assess(project: &str, files: &[(&'static str, &'static str)]) -> Option<ViewLayerAssessment> {
    assess_view_layer(project, Some(&Fake(files.to_vec()))).expect("assess")
}

fn views(files: &[(&'static str, &'static str)]) -> ViewLayerAssessment {
    assess("/p", files).expect("assessed")
}

const SERVICE: &str =
    "namespace Stargazing { public class TelescopeService : ITelescopeService { } }";
const LENS_VIEW: &str = "public class LensView : MonoBehaviour { }";

#[test]
fn reports_no_views_when_prefabs_exist_and_nothing_drives_them() {
    let result = views(&[
        ("/p/Assets/Modules/Observatory/TelescopeService.cs", SERVICE),
        (
            "/p/Assets/Modules/Observatory/TelescopeSystem.cs",
            "public class TelescopeSystem : SystemBase { }",
        ),
        ("/p/Assets/Modules/Observatory/Prefabs/Lens.prefab", ""),
    ]);

    assert!(!result.has_views);
    assert_eq!(result.prefab_count, 1);
    assert_eq!(result.script_count, 2);
}

#[test]
fn counts_a_mono_behaviour_as_a_view() {
    let result = views(&[
        ("/p/Assets/Modules/Observatory/LensView.cs", LENS_VIEW),
        ("/p/Assets/Modules/Observatory/Prefabs/Lens.prefab", ""),
    ]);

    assert!(result.has_views);
}

#[test]
fn counts_strada_cores_own_bridge_as_a_view() {
    let result = views(&[
        (
            "/p/Assets/Modules/Observatory/LensBinding.cs",
            "public class LensBinding : EntityMediator { }",
        ),
        ("/p/Assets/Modules/Observatory/Prefabs/Lens.prefab", ""),
    ]);

    assert!(result.has_views);
}

#[test]
fn says_nothing_about_a_project_with_no_prefabs_to_render() {
    assert_eq!(assess("/p", &[("/p/Assets/Lib/Thing.cs", SERVICE)]), None);
}

#[test]
fn does_not_count_a_test_as_the_projects_view_layer() {
    let result = views(&[
        (
            "/p/Assets/Tests/PlayMode/StartupProbe.cs",
            "public class StartupProbe : MonoBehaviour { }",
        ),
        ("/p/Assets/Modules/Observatory/TelescopeService.cs", SERVICE),
        ("/p/Assets/Modules/Observatory/Prefabs/Lens.prefab", ""),
    ]);

    assert!(!result.has_views);
    assert_eq!(result.script_count, 1);
}

#[test]
fn reports_a_scene_with_no_camera() {
    let result = views(&[
        ("/p/Assets/Modules/Observatory/LensView.cs", LENS_VIEW),
        (
            "/p/Assets/Modules/Observatory/Prefabs/Lens.prefab",
            "SpriteRenderer:",
        ),
        ("/p/Assets/Scenes/Dome.unity", "GameObject:\nTransform:"),
    ]);

    assert_eq!(result.camersless_scenes, ["Dome.unity"]);
}

#[test]
fn names_a_cameraless_scene_by_its_file_name_with_windows_paths() {
    let result = assess(
        "C:\\p",
        &[
            (
                "C:\\p\\Assets\\Modules\\Observatory\\LensView.cs",
                LENS_VIEW,
            ),
            (
                "C:\\p\\Assets\\Modules\\Observatory\\Prefabs\\Lens.prefab",
                "SpriteRenderer:",
            ),
            (
                "C:\\p\\Assets\\Scenes\\Dome.unity",
                "GameObject:\nTransform:",
            ),
        ],
    )
    .expect("assessed");

    assert_eq!(result.camersless_scenes, ["Dome.unity"]);
}

#[test]
fn says_nothing_about_a_scene_that_has_one() {
    let result = views(&[
        ("/p/Assets/Modules/Observatory/LensView.cs", LENS_VIEW),
        (
            "/p/Assets/Modules/Observatory/Prefabs/Lens.prefab",
            "SpriteRenderer:",
        ),
        (
            "/p/Assets/Scenes/Dome.unity",
            "GameObject:\nCamera:\n  m_Enabled: 1",
        ),
    ]);

    assert!(result.camersless_scenes.is_empty());
}
