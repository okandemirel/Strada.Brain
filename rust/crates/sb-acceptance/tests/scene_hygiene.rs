//! `campaign/scene-hygiene.test.ts` and `campaign/scene-hygiene-entry.test.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;

use sb_acceptance::campaign::scene_hygiene::*;
use sb_replay::TempDir;

/// The entry test's `io(files)`: a path answers for the key it ends with.
struct Files<'a>(&'a [(&'a str, String)]);

impl SceneHygieneIo for Files<'_> {
    fn exists(&self, path: &str) -> bool {
        let path = slashed(path);
        self.0.iter().any(|(k, _)| path.ends_with(k))
    }

    fn read_file(&self, path: &str) -> Result<String, String> {
        let path = slashed(path);
        self.0
            .iter()
            .find(|(k, _)| path.ends_with(k))
            .map(|(_, v)| v.clone())
            .ok_or_else(|| "missing".to_owned())
    }
}

/// The keys are written with `/`; the product joins with the system's separator.
fn slashed(path: &str) -> String {
    path.replace(std::path::MAIN_SEPARATOR, "/")
}

const SETTINGS: &str = "ProjectSettings/EditorBuildSettings.asset";

fn settings(paths: &[&str]) -> String {
    let mut lines = vec!["EditorBuildSettings:".to_owned(), "  m_Scenes:".to_owned()];
    for p in paths {
        lines.push("  - enabled: 1".to_owned());
        lines.push(format!("    path: {p}"));
    }
    lines.join("\n")
}

fn repeat(line: &str, count: usize) -> String {
    vec![line; count].join("\n")
}

fn assess(files: &[(&str, String)]) -> SceneHygieneReport {
    assess_scene_hygiene("/p", &Files(files)).unwrap()
}

fn entry(report: &SceneHygieneReport) -> &str {
    &report.entry.as_ref().expect("an entry").path
}

fn kind(report: &SceneHygieneReport) -> Option<&'static str> {
    report.refusal.as_ref().map(|r| r.kind.as_str())
}

#[test]
fn counts_a_prefab_composed_scene_as_content() {
    let report = assess(&[
        (SETTINGS, settings(&["Assets/Scenes/Game.unity"])),
        (
            "Assets/Scenes/Game.unity",
            "PrefabInstance:\n  x: 1\nPrefabInstance:\n  x: 2\nPrefabInstance:\n  x: 3".to_owned(),
        ),
    ]);
    assert!(report.refusal.is_none());
    assert_eq!(entry(&report), "Assets/Scenes/Game.unity");
    assert_eq!(report.entry.unwrap().objects, 3.0);
}

#[test]
fn an_empty_first_scene_neither_claims_index_0_nor_erases_the_rest() {
    let empty = assess(&[
        (
            SETTINGS,
            settings(&["Assets/Scenes/Boot.unity", "Assets/Scenes/Game.unity"]),
        ),
        ("Assets/Scenes/Boot.unity", String::new()),
        ("Assets/Scenes/Game.unity", repeat("GameObject:", 20)),
    ]);
    assert!(empty.refusal.is_none());
    assert_eq!(entry(&empty), "Assets/Scenes/Game.unity");
    assert_eq!(
        empty.build_opens_instead.as_ref().unwrap().path,
        "Assets/Scenes/Boot.unity"
    );
    assert!(render_scene_hygiene(&empty).contains("opens `Boot.unity` FIRST"));

    let all_empty = assess(&[
        (
            SETTINGS,
            settings(&["Assets/Scenes/A.unity", "Assets/Scenes/B.unity"]),
        ),
        ("Assets/Scenes/A.unity", String::new()),
        ("Assets/Scenes/B.unity", String::new()),
    ]);
    assert_eq!(kind(&all_empty), Some("entry-unidentifiable"));
}

#[test]
fn names_the_scene_the_build_opens_and_the_richer_one_beside_it() {
    let report = assess(&[
        (
            SETTINGS,
            settings(&[
                "Assets/Scenes/TideSandbox.unity",
                "Assets/Scenes/Concourse.unity",
            ]),
        ),
        ("Assets/Scenes/TideSandbox.unity", repeat("GameObject:", 9)),
        ("Assets/Scenes/Concourse.unity", repeat("GameObject:", 4)),
    ]);
    assert_eq!(entry(&report), "Assets/Scenes/TideSandbox.unity");
    assert_eq!(
        report.richest.as_ref().unwrap().path,
        "Assets/Scenes/Concourse.unity"
    );
    assert!(render_scene_hygiene(&report).contains("NOT what the build opens"));
}

// The real file system, through the default io.

fn scene_text(objects: usize) -> String {
    repeat("GameObject:\n  m_Name: X", objects)
}

/// A project whose build settings enable exactly these scenes.
fn project(scenes: &[(&str, usize)], disabled: &[&str]) -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    let mut lines = vec![
        "%YAML 1.1".to_owned(),
        "EditorBuildSettings:".to_owned(),
        "  m_Scenes:".to_owned(),
    ];
    for (relative, objects) in scenes {
        let absolute = dir.join(relative);
        fs::create_dir_all(std::path::Path::new(&absolute).parent().unwrap()).unwrap();
        fs::write(&absolute, scene_text(*objects)).unwrap();
        lines.push("  - enabled: 1".to_owned());
        lines.push(format!("    path: {relative}"));
        lines.push("    guid: 0000".to_owned());
    }
    for relative in disabled {
        lines.push("  - enabled: 0".to_owned());
        lines.push(format!("    path: {relative}"));
        lines.push("    guid: 0000".to_owned());
    }
    fs::write(dir.join(SETTINGS), lines.join("\n")).unwrap();
    dir
}

fn on_disk(dir: &TempDir) -> SceneHygieneReport {
    assess_scene_hygiene(&dir.path(), &DefaultSceneHygieneIo).unwrap()
}

fn sorted(scenes: &[HygieneScene]) -> Vec<&str> {
    let mut paths: Vec<&str> = scenes.iter().map(|s| s.path.as_str()).collect();
    paths.sort_unstable();
    paths
}

const CLUTTERED_DELIVERY: [(&str, usize); 10] = [
    ("Assets/Scenes/Atrium.unity", 4),
    ("Assets/Scenes/Observatory.unity", 7),
    ("Assets/Scenes/KelpSandbox.unity", 6),
    (
        "Assets/InitTestScene7c1e3a90-52d4-4f0b-9e6a-b83d1c05f2a7.unity",
        5,
    ),
    ("Assets/Scenes/Ballroom.unity", 2),
    ("Assets/Scenes/DockSmokeTest.unity", 5),
    ("Assets/Modules/AtlasModule/Scenes/AtlasPreview.unity", 1),
    ("Assets/Scenes/Greenhouse.unity", 5),
    ("Assets/Scenes/ReefTestScene.unity", 3),
    ("Assets/Scenes/Planetarium.unity", 21),
];

#[test]
fn names_the_entry_scene_and_discloses_every_other_enabled_scene() {
    let report = on_disk(&project(&CLUTTERED_DELIVERY, &[]));
    assert!(report.refusal.is_none());
    assert_eq!(report.enabled.len(), 10);
    assert_eq!(entry(&report), "Assets/Scenes/Atrium.unity");
    assert_eq!(report.entry.as_ref().unwrap().objects, 4.0);
    assert_eq!(
        report.richest.as_ref().unwrap().path,
        "Assets/Scenes/Planetarium.unity"
    );
    assert_eq!(report.other_enabled, 9);
    assert_eq!(
        sorted(&report.scaffolding),
        [
            "Assets/InitTestScene7c1e3a90-52d4-4f0b-9e6a-b83d1c05f2a7.unity",
            "Assets/Modules/AtlasModule/Scenes/AtlasPreview.unity",
            "Assets/Scenes/Ballroom.unity",
            "Assets/Scenes/DockSmokeTest.unity",
            "Assets/Scenes/KelpSandbox.unity",
            "Assets/Scenes/ReefTestScene.unity",
        ]
    );
    assert_eq!(
        sorted(&report.unclassified),
        [
            "Assets/Scenes/Greenhouse.unity",
            "Assets/Scenes/Observatory.unity",
            "Assets/Scenes/Planetarium.unity",
        ]
    );
    let text = render_scene_hygiene(&report);
    for part in [
        "Assets/Scenes/Atrium.unity",
        "Planetarium.unity",
        "21 objects",
        "9 other scenes are enabled",
        "6 of them",
        "verification scaffolding",
        "ReefTestScene.unity",
        "3 match neither",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn discloses_nothing_extra_when_one_scene_is_enabled_and_it_is_the_game() {
    let report = on_disk(&project(&[("Assets/Scenes/Harbour.unity", 12)], &[]));
    assert!(report.refusal.is_none());
    assert_eq!(entry(&report), "Assets/Scenes/Harbour.unity");
    assert_eq!(report.other_enabled, 0);
    assert!(report.scaffolding.is_empty());
    let text = render_scene_hygiene(&report);
    assert!(text.contains("Assets/Scenes/Harbour.unity"));
    assert!(!text.contains("scaffolding"));
    assert!(!text.contains("other scenes are enabled"));
}

#[test]
fn refuses_when_the_build_has_no_enabled_scene_at_all() {
    let report = on_disk(&project(&[], &["Assets/Scenes/Harbour.unity"]));
    assert_eq!(kind(&report), Some("no-enabled-scene"));
    assert!(
        report
            .refusal
            .as_ref()
            .unwrap()
            .detail
            .contains("no scene is enabled")
    );
    assert!(report.entry.is_none());
}

#[test]
fn refuses_when_no_enabled_scene_can_be_read() {
    let dir = project(&[("Assets/Scenes/Ghost.unity", 4)], &[]);
    fs::remove_file(dir.join("Assets/Scenes/Ghost.unity")).unwrap();
    let report = on_disk(&dir);
    assert_eq!(kind(&report), Some("entry-unidentifiable"));
    assert_eq!(report.unreadable, ["Assets/Scenes/Ghost.unity"]);
}

#[test]
fn refuses_when_every_enabled_scene_is_empty() {
    let report = on_disk(&project(&[("Assets/Scenes/Empty.unity", 0)], &[]));
    assert_eq!(kind(&report), Some("entry-unidentifiable"));
    assert!(report.refusal.unwrap().detail.contains("0 GameObjects"));
}

#[test]
fn does_not_refuse_when_build_settings_cannot_be_measured() {
    let report = on_disk(&TempDir::new().unwrap());
    assert!(!report.measurable);
    assert!(report.refusal.is_none());
    assert!(
        report
            .note
            .as_deref()
            .unwrap()
            .contains("EditorBuildSettings.asset")
    );
    assert!(render_scene_hygiene(&report).contains("could not be measured"));
}

#[test]
fn names_one_entry_deterministically_when_two_scenes_tie() {
    let report = on_disk(&project(
        &[("Assets/Scenes/B.unity", 9), ("Assets/Scenes/A.unity", 9)],
        &[],
    ));
    assert!(report.refusal.is_none());
    assert_eq!(entry(&report), "Assets/Scenes/B.unity");
    assert_eq!(report.entry_tied, ["Assets/Scenes/A.unity"]);
    assert!(render_scene_hygiene(&report).contains("tie"));
}

#[test]
fn reads_a_scene_path_containing_spaces() {
    let report = on_disk(&project(&[("Assets/Scenes/My Game.unity", 8)], &[]));
    assert_eq!(entry(&report), "Assets/Scenes/My Game.unity");
}

#[test]
fn writes_the_object_counts_the_assessment_reads_back() {
    let dir = project(&[("Assets/Scenes/X.unity", 3)], &[]);
    let written = fs::read_to_string(dir.join("Assets/Scenes/X.unity")).unwrap();
    assert_eq!(
        written
            .lines()
            .filter(|l| l.starts_with("GameObject:"))
            .count(),
        3
    );
}

/// Which list of an invented cider-press delivery a second scene of 6 objects lands in.
fn classify(name: &str) -> &'static str {
    let path = format!("Assets/Scenes/{name}");
    let report = on_disk(&project(
        &[("Assets/Scenes/OrchardYard.unity", 12), (&path, 6)],
        &[],
    ));
    assert_eq!(entry(&report), "Assets/Scenes/OrchardYard.unity");
    if report.scaffolding.iter().any(|s| s.path == path) {
        "scaffolding"
    } else if report.unclassified.iter().any(|s| s.path == path) {
        "unclassified"
    } else {
        "neither"
    }
}

#[test]
fn calls_it_scaffolding_on_the_word_a_developer_wrote() {
    for name in [
        "PressTestScene.unity",
        "CiderSmokeTest.unity",
        "BarrelSandbox.unity",
        "LanternScratch.unity",
        "GraftPlayground.unity",
        "BridgeDebug.unity",
    ] {
        assert_eq!(classify(name), "scaffolding", "{name}");
    }
}

#[test]
fn still_catches_unitys_own_generated_init_test_scene() {
    assert_eq!(
        classify("InitTestScene9f14bc02-7d35-48ae-a610-5c2b9d0e41f7.unity"),
        "scaffolding"
    );
}

#[test]
fn leaves_it_unclassified_when_the_word_alone_is_not_a_verdict() {
    for name in [
        "ShowcaseAvenue.unity",
        "BoundaryHedge.unity",
        "AssembledPress.unity",
        "VerificationFair.unity",
        "VerifiedHarvest.unity",
    ] {
        assert_eq!(classify(name), "unclassified", "{name}");
    }
}

#[test]
fn leaves_it_unclassified_when_the_token_is_part_of_another_word() {
    for name in ["Contest.unity", "ScratcherTrellis.unity"] {
        assert_eq!(classify(name), "unclassified", "{name}");
    }
}
