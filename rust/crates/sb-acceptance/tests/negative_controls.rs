//! `negative-controls.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use sb_acceptance::campaign::negative_controls::{
    NegativeControl, describe_negative_controls, run_negative_controls,
};
use sb_js::JsString;
use sb_replay::TempDir;

const UNITY_HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const CAMERA: &str = "--- !u!20 &20\nCamera:\n  m_Enabled: 1\n";
const PREFAB: &str = "--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}\n";
const ANDROID_GDD: &str = "# Harbor Light\n\nAn Android game, portrait only.\n";

fn put(root: &TempDir, rel: &str, body: &str) {
    let at = root.join(rel);
    fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
    fs::write(at, body).unwrap();
}

fn project() -> TempDir {
    let root = TempDir::new().unwrap();
    put(
        &root,
        "Assets/Modules/Harbor/Scripts/BeamService.cs",
        "public class BeamService : IBeamService { }",
    );
    put(
        &root,
        "Assets/Modules/Harbor/Scripts/HarborModuleConfig.cs",
        "public class HarborModuleConfig : ModuleConfig {\n  public override void Configure(IContainerBuilder b) { b.RegisterService<IBeamService, BeamService>(); }\n}",
    );
    put(
        &root,
        "Assets/Scenes/Harbor.unity",
        &format!("{UNITY_HEADER}{CAMERA}{PREFAB}"),
    );
    put(
        &root,
        "ProjectSettings/ProjectSettings.asset",
        "PlayerSettings:\n  companyName: Harbor Works\n  productName: Harbor Light\n  defaultScreenOrientation: 1\n  applicationIdentifier:\n    Android: com.harborworks.harborlight",
    );
    root
}

fn controls(root: &TempDir, gdd: &str, handheld: bool) -> Vec<NegativeControl> {
    run_negative_controls(&root.path(), Some(gdd), handheld, None).unwrap()
}

fn gate<'a>(controls: &'a [NegativeControl], name: &str) -> &'a NegativeControl {
    controls.iter().find(|c| c.gate == name).unwrap()
}

#[test]
fn shows_the_registration_gate_catching_a_project_whose_registrations_are_gone() {
    let all = controls(&project(), ANDROID_GDD, true);
    let registration = gate(&all, "service registration");
    assert_eq!(registration.skipped, None);
    assert!(registration.fired);
    assert!(
        registration
            .detail
            .to_string_lossy()
            .contains("names 1 unregistered service(s) where the delivery names 0")
    );
}

#[test]
fn shows_the_identity_gate_catching_a_handheld_build_with_nobodys_name_on_it() {
    let all = controls(&project(), ANDROID_GDD, true);
    let identity = gate(&all, "app identity");
    assert!(identity.fired);
    assert!(identity.detail.to_string_lossy().contains("handheld"));
}

#[test]
fn says_a_control_is_not_applicable_rather_than_counting_it_as_passed() {
    let all = controls(&project(), "Windows only.", false);
    let identity = gate(&all, "app identity");
    assert!(!identity.fired);
    assert!(
        identity
            .skipped
            .as_deref()
            .unwrap()
            .contains("no handheld platform")
    );
    let lines = describe_negative_controls(&all);
    assert_eq!(lines.len(), 4);
    assert!(lines[0].to_string_lossy().contains("not applicable"));
}

#[test]
fn does_not_run_a_control_it_cannot_set_up_and_says_which() {
    let root = TempDir::new().unwrap();
    put(
        &root,
        "Assets/Scenes/Harbor.unity",
        &format!("{UNITY_HEADER}{CAMERA}"),
    );
    let all = controls(&root, ANDROID_GDD, true);
    let structural = gate(&all, "built as specified");
    assert!(!structural.fired);
    let why = structural.skipped.clone().unwrap_or_default();
    assert!(
        [
            "ALREADY refused",
            "could not be measured",
            "nothing to remove",
            "instantiates a prefab",
            "ships no scene"
        ]
        .iter()
        .any(|p| why.contains(p)),
        "{why}"
    );
    assert!(
        gate(&all, "service registration")
            .skipped
            .as_deref()
            .unwrap()
            .contains("no service class")
    );
}

#[test]
fn does_not_call_a_gate_dead_for_a_defect_that_never_applied_to_this_game() {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.join("Assets/Art")).unwrap();
    put(
        &root,
        "Assets/Scenes/Harbor.unity",
        &format!(
            "{UNITY_HEADER}{CAMERA}--- !u!1001 &1001\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}}\n--- !u!212 &212\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {{fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}}\n"
        ),
    );
    let all = controls(&root, ANDROID_GDD, true);
    let structural = gate(&all, "built as specified");
    assert!(structural.fired || structural.skipped.is_some());
}

fn read_all(dir: &Path, out: &mut BTreeMap<std::path::PathBuf, String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let at = entry.unwrap().path();
        if at.is_dir() {
            read_all(&at, out);
        } else {
            out.insert(at.clone(), fs::read_to_string(&at).unwrap());
        }
    }
}

#[test]
fn changes_nothing_on_disk() {
    let root = project();
    let snapshot = || {
        let mut out = BTreeMap::new();
        read_all(Path::new(&root.path()), &mut out);
        out
    };
    let before = snapshot();
    controls(&root, ANDROID_GDD, true);
    assert_eq!(snapshot(), before);
}

fn entry(gate: &str, defect: &str, fired: bool, skipped: Option<&str>) -> NegativeControl {
    NegativeControl {
        gate: gate.to_owned(),
        defect: defect.to_owned(),
        fired,
        skipped: skipped.map(str::to_owned),
        detail: JsString::from("refused"),
    }
}

#[test]
fn counts_what_ran_and_says_so_in_one_line() {
    let lines: Vec<String> = describe_negative_controls(&[
        entry("a", "x", true, None),
        entry("b", "y", false, None),
        entry("c", "z", false, Some("nothing to break")),
    ])
    .iter()
    .map(JsString::to_string_lossy)
    .collect();
    assert_eq!(
        lines[0],
        "Negative controls: 1 of 2 gates refused the project once it was broken on purpose, 1 not applicable"
    );
    assert!(lines[1].contains("a: FIRED"));
    assert!(lines[2].contains("b: DID NOT FIRE"));
    assert!(lines[3].contains("c: not run"));
}

#[test]
fn says_plainly_when_no_control_could_run() {
    let lines = describe_negative_controls(&[entry("a", "x", false, Some("no scene"))]);
    assert!(lines[0].to_string_lossy().contains("none could run"));
}
