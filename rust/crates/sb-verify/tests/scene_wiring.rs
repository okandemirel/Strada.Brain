//! `src/agents/autonomy/scene-wiring.test.ts`

use sb_verify::agents::autonomy::scene_wiring::{
    Matcher, ProblemKind, SceneWiringIo, SceneWiringReport, assess_scene_wiring,
};

/// A project that exists only as a file listing.
struct Project(Vec<(&'static str, String)>);

impl SceneWiringIo for Project {
    fn list_files(&self, _dir: &str, _matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.0.iter().map(|(k, _)| (*k).to_owned()).collect()
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        Ok(self
            .0
            .iter()
            .find(|(k, _)| *k == path)
            .map_or_else(String::new, |(_, v)| v.clone()))
    }

    fn exists(&self, path: &str) -> bool {
        path.ends_with("Assets") || self.0.iter().any(|(k, _)| *k == path)
    }
}

fn project(files: &[(&'static str, &str)]) -> Project {
    Project(files.iter().map(|(k, v)| (*k, (*v).to_owned())).collect())
}

fn assess(io: &dyn SceneWiringIo) -> SceneWiringReport {
    assess_scene_wiring("/p", Some(io)).expect("assess")
}

fn kinds(report: &SceneWiringReport) -> Vec<ProblemKind> {
    report.problems.iter().map(|p| p.kind).collect()
}

fn detail(report: &SceneWiringReport, kind: ProblemKind) -> &str {
    report
        .problems
        .iter()
        .find(|p| p.kind == kind)
        .map_or("", |p| p.detail.as_str())
}

const WIRED_SCENE: &str = "
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: aaaa, type: 3}
  _gameConfig: {fileID: 11400000, guid: bbbb, type: 2}
";

const UNWIRED_SCENE: &str = "
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: aaaa, type: 3}
  _gameConfig: {fileID: 0}
";

#[test]
fn passes_when_a_scene_wires_a_bootstrapper_to_a_config_that_exists() {
    let report = assess(&project(&[
        (
            "/p/Assets/Modules/AlmanacModule/Scripts/AlmanacModuleConfig.cs",
            "",
        ),
        ("/p/Assets/Generated/AlmanacModuleConfig.asset", ""),
        ("/p/Assets/Scenes/Main.unity", WIRED_SCENE),
    ]));

    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(report.wired);
}

#[test]
fn fails_a_run_that_produced_code_and_no_scene() {
    let report = assess(&project(&[
        (
            "/p/Assets/Modules/AlmanacModule/Scripts/AlmanacModuleConfig.cs",
            "",
        ),
        ("/p/Assets/Modules/AlmanacModule/AlmanacModule.asmdef", ""),
    ]));

    assert!(!report.wired);
    assert!(kinds(&report).contains(&ProblemKind::NoScene));
}

#[test]
fn fails_a_module_config_class_with_no_asset_behind_it() {
    let report = assess(&project(&[
        (
            "/p/Assets/Modules/AlmanacModule/Scripts/AlmanacModuleConfig.cs",
            "",
        ),
        ("/p/Assets/Scenes/Main.unity", WIRED_SCENE),
    ]));

    assert!(kinds(&report).contains(&ProblemKind::MissingConfigAsset));
    assert!(detail(&report, ProblemKind::MissingConfigAsset).contains("AlmanacModuleConfig"));
}

#[test]
fn fails_a_scene_with_no_bootstrapper_in_it() {
    let report = assess(&project(&[(
        "/p/Assets/Scenes/Main.unity",
        "GameObject:\n  m_Name: Camera\n",
    )]));

    assert!(kinds(&report).contains(&ProblemKind::NoBootstrapper));
}

#[test]
fn fails_a_bootstrapper_assigned_to_nothing() {
    let report = assess(&project(&[
        ("/p/Assets/Generated/AlmanacModuleConfig.asset", ""),
        (
            "/p/Assets/Modules/AlmanacModule/Scripts/AlmanacModuleConfig.cs",
            "",
        ),
        ("/p/Assets/Scenes/Main.unity", UNWIRED_SCENE),
    ]));

    assert!(!report.wired);
    assert!(kinds(&report).contains(&ProblemKind::UnwiredBootstrapper));
    assert!(detail(&report, ProblemKind::UnwiredBootstrapper).contains("fileID: 0"));
}

#[test]
fn does_not_mistake_a_present_field_for_an_assigned_one() {
    let wired = assess(&project(&[("/p/Assets/Scenes/A.unity", WIRED_SCENE)]));
    let unwired = assess(&project(&[("/p/Assets/Scenes/A.unity", UNWIRED_SCENE)]));

    assert!(!kinds(&wired).contains(&ProblemKind::UnwiredBootstrapper));
    assert!(kinds(&unwired).contains(&ProblemKind::UnwiredBootstrapper));
}

struct NoAssets;

impl SceneWiringIo for NoAssets {
    fn list_files(&self, _dir: &str, _matches: Option<&Matcher<'_>>) -> Vec<String> {
        Vec::new()
    }

    fn read_file(&self, _path: &str) -> std::io::Result<String> {
        Ok(String::new())
    }

    fn exists(&self, _path: &str) -> bool {
        false
    }
}

#[test]
fn reports_a_project_with_no_assets_directory() {
    let report = assess_scene_wiring("/nowhere", Some(&NoAssets)).expect("assess");

    assert!(!report.wired);
    assert_eq!(report.problems.len(), 1);
}

const CONFIG_ASSET: &str = "
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_Script: {fileID: 11500000, guid: c0ffee00c0ffee00c0ffee00c0ffee00, type: 3}
  m_Name: CensusModule
";
const CENSUS_META: &str = "guid: c0ffee00c0ffee00c0ffee00c0ffee00\n";

#[test]
fn recognises_the_asset_by_the_script_it_instantiates() {
    let report = assess(&project(&[
        ("/p/Assets/Modules/Census/CensusModuleConfig.cs", ""),
        (
            "/p/Assets/Modules/Census/CensusModuleConfig.cs.meta",
            CENSUS_META,
        ),
        ("/p/Assets/Generated/CensusModule.asset", CONFIG_ASSET),
        ("/p/Assets/Scenes/Main.unity", WIRED_SCENE),
    ]));

    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(report.wired);
}

#[test]
fn still_accuses_when_no_asset_instantiates_the_class() {
    let other = CONFIG_ASSET.replacen(
        "c0ffee00c0ffee00c0ffee00c0ffee00",
        "dddddddddddddddddddddddddddddddd",
        1,
    );
    let report = assess(&project(&[
        ("/p/Assets/Modules/Census/CensusModuleConfig.cs", ""),
        (
            "/p/Assets/Modules/Census/CensusModuleConfig.cs.meta",
            CENSUS_META,
        ),
        ("/p/Assets/Settings/Other.asset", &other),
        ("/p/Assets/Scenes/Main.unity", WIRED_SCENE),
    ]));

    assert!(kinds(&report).contains(&ProblemKind::MissingConfigAsset));
}

#[test]
fn falls_back_to_the_name_when_the_project_has_no_meta_files() {
    let report = assess(&project(&[
        ("/p/Assets/Modules/Almanac/AlmanacModuleConfig.cs", ""),
        ("/p/Assets/Generated/AlmanacModuleConfig.asset", ""),
        ("/p/Assets/Scenes/Main.unity", WIRED_SCENE),
    ]));

    assert!(report.wired);
}
