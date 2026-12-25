//! The cases of `src/campaign/how-to-run.test.ts`. The scene hygiene one of them measures with
//! is a later unit (`campaign/scene-hygiene.ts`): its facts are written out here.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::how_to_run::*;
use sb_js::{JsString, len16};
use sb_replay::TempDir;

/// A converted design document's shape (invented text).
fn flattened_table_gdd() -> String {
    [
        "TRENCH SALVAGE — DESIGN NOTES",
        "Sections: crew, the turn and its core loop, salvage prices",
        "",
        "THE TURN AND ITS CORE LOOP",
        "Core loop owner: systems design; route rule changes go through the dive lead",
        "",
        "Turn structure",
        "Step",
        "What happens",
        "Survey",
        "Sweep the wreck field with sonar before committing a diver.",
        "Core loop",
        "Plot a dive route, then winch salvage aboard before the air runs out. Each haul is \
         weighed and sold at the next port.",
        "Surfacing",
        "Trim the ballast on the way up, or the next dive starts late.",
    ]
    .join("\n")
}

fn core_loop(text: &str) -> Option<String> {
    extract_core_loop(text)
        .unwrap()
        .map(|v| v.to_string_lossy())
}

#[test]
fn takes_the_labelled_fields_value_not_a_heading_and_not_a_look_alike_line() {
    assert_eq!(
        core_loop(&flattened_table_gdd()).as_deref(),
        Some(
            "Plot a dive route, then winch salvage aboard before the air runs out. Each haul is \
             weighed and sold at the next port."
        )
    );
}

#[test]
fn reads_the_inline_core_loop_form_too() {
    assert_eq!(
        core_loop("# Design\n\n**Core loop:** Stack the blocks, clear the line.\n").as_deref(),
        Some("Stack the blocks, clear the line.")
    );
}

#[test]
fn returns_nothing_when_the_gdd_names_no_core_mechanic_field_it_never_guesses() {
    let text = "# Game\n\nIt is a game about salvage.\n\n## Levels\n\nThere are many.";
    assert_eq!(core_loop(text), None);
}

#[test]
fn does_not_take_a_heading_as_the_value_of_a_bare_label() {
    let text = "Core mechanic\n\n## 2. DIVE PLANNING\n\nEach turn is one minute of dive time.";
    assert_eq!(core_loop(text), None);
}

/// A long value is cut at 600 UTF-16 units, also inside a surrogate pair, and says so.
#[test]
fn a_long_value_is_cut_in_utf16_units_and_the_cut_is_announced() {
    let value = format!("{}😀tail", "a".repeat(599));
    let cut = extract_core_loop(&format!("Core loop: {value}"))
        .unwrap()
        .unwrap();
    let mut expected = JsString::from("a".repeat(599).as_str());
    expected.push(&JsString::from_units(vec![0xD83D]));
    expected.push_str(&format!("… (quoted to 600 of {} chars)", len16(&value)));
    assert_eq!(cut, expected);
}

fn version_of(root: &str) -> UnityVersion {
    read_unity_version(root, read_file_utf8)
}

#[test]
fn reads_the_editor_version_off_project_version_txt() {
    let root = TempDir::new().unwrap();
    std::fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    std::fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.41f1\nm_EditorVersionWithRevision: 6000.0.41f1 (5f2c8e7a91d0)\n",
    )
    .unwrap();
    assert_eq!(
        version_of(&root.path()),
        UnityVersion {
            version: Some("6000.0.41f1".to_owned()),
            note: None
        }
    );
}

#[test]
fn says_why_it_is_unknown_rather_than_inventing_one() {
    let root = TempDir::new().unwrap();
    let result = version_of(&root.path());
    assert_eq!(result.version, None);
    assert!(result.note.unwrap().contains("ProjectVersion.txt"));
}

#[test]
fn names_the_file_as_unity_writes_it_on_windows_too_not_with_backslashes() {
    let root = "C:\\Games\\TrenchSalvage";
    let unreadable = read_unity_version(root, |_| Err("ENOENT".to_owned()));
    assert_eq!(
        unreadable.note.as_deref(),
        Some("ProjectSettings/ProjectVersion.txt could not be read (ENOENT)")
    );
    let unnamed = read_unity_version(root, |_| {
        Ok("m_EditorVersionWithRevision: 6000.0.41f1\n".to_owned())
    });
    assert_eq!(
        unnamed.note.as_deref(),
        Some("ProjectSettings/ProjectVersion.txt names no m_EditorVersion line")
    );
}

fn owned(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|&s| s.to_owned()).collect()
}

fn measured() -> HowToRunFacts {
    HowToRunFacts {
        project_root: "/tmp/TrenchSalvage".to_owned(),
        unity_version: owned("6000.0.41f1"),
        entry_scene: owned("Assets/Scenes/DiveCampaign.unity"),
        entry_objects: Some(47.0),
        scaffolding: strings(&[
            "Assets/Scenes/SonarSandbox.unity",
            "Assets/Scenes/WinchPrototype.unity",
        ]),
        unclassified: strings(&["Assets/Scenes/Drydock.unity"]),
        other_enabled: 3.0,
        core_loop: owned("Plot a dive route, then winch salvage aboard before the air runs out."),
        gdd_path: owned("docs/TrenchSalvage_Design.md"),
        suite_verdict: owned(
            "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole \
             PlayMode suite)",
        ),
        suite_unfiltered: Some(true),
        test_platform: owned("PlayMode"),
        ..HowToRunFacts::default()
    }
}

#[test]
fn writes_only_measured_facts_each_attributed_to_what_measured_it() {
    let text = render_how_to_run(&measured());
    for part in [
        "6000.0.41f1",
        "ProjectSettings/ProjectVersion.txt",
        "Assets/Scenes/DiveCampaign.unity",
        "EditorBuildSettings.asset",
        "Plot a dive route, then winch salvage aboard",
        "docs/TrenchSalvage_Design.md",
        "83 of 83",
        "-testPlatform PlayMode",
        "SonarSandbox.unity",
        "WinchPrototype.unity",
        "Drydock.unity",
        "not classified as scaffolding",
    ] {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.contains("Unknown"));
}

#[test]
fn says_unknown_with_the_reason_for_every_field_nothing_measured() {
    let text = render_how_to_run(&HowToRunFacts {
        project_root: "/tmp/Empty".to_owned(),
        unity_version_note: owned(
            "ProjectSettings/ProjectVersion.txt could not be read (not found)",
        ),
        entry_note: owned(
            "ProjectSettings/EditorBuildSettings.asset could not be read (not found)",
        ),
        core_loop_note: owned("no GDD path was recorded for this campaign"),
        suite_note: owned("the final sprint recorded no test verdict"),
        ..HowToRunFacts::default()
    });
    for part in [
        "Unknown — ProjectSettings/ProjectVersion.txt could not be read",
        "Unknown — ProjectSettings/EditorBuildSettings.asset could not be read",
        "Unknown — no GDD path was recorded",
        "Unknown — the final sprint recorded no test verdict",
    ] {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.contains(".unity"));
    let version = sb_js::Regex::new(r"\d{4}\.\d\.\d+f\d", "")
        .unwrap()
        .test(&text);
    assert_eq!(version, Ok(false));
}

#[test]
fn states_no_build_settings_fact_when_no_entry_scene_was_named_audit_campaign_6() {
    // The three hygiene results without an entry scene: unreadable Build Settings, no enabled
    // scene, and no usable scene among two enabled ones.
    for (note, other_enabled) in [
        (
            "ProjectSettings/EditorBuildSettings.asset could not be read",
            0.0,
        ),
        ("no scene is enabled in Build Settings", 0.0),
        ("no enabled scene holds any GameObject", 2.0),
    ] {
        let text = render_how_to_run(&HowToRunFacts {
            project_root: "/tmp/howto".to_owned(),
            entry_note: owned(note),
            other_enabled,
            ..HowToRunFacts::default()
        });
        let section = text.split("## What is scaffolding").nth(1).unwrap();
        assert!(!section.contains("nothing else"));
        assert!(!section.contains("besides the entry scene"));
        assert!(section.contains(&format!("Unknown — {note}")));
    }
}

#[test]
fn does_not_claim_the_suite_is_the_whole_suite_when_the_green_was_filtered() {
    let text = render_how_to_run(&HowToRunFacts {
        suite_verdict: owned("42 of 42 tests passed"),
        suite_unfiltered: Some(false),
        ..measured()
    });
    assert!(text.contains("FILTERED"));
    assert!(!text.contains("the whole suite was seen to pass"));
}

#[test]
fn does_not_invent_a_test_platform_the_verdict_never_named() {
    let text = render_how_to_run(&HowToRunFacts {
        test_platform: None,
        ..measured()
    });
    assert!(text.contains("-testPlatform"));
    assert!(text.contains("the recorded verdict does not name which suite ran"));
}

#[test]
fn owns_one_suite_command_and_reads_the_platform_off_the_verdict_rather_than_guessing() {
    let platform = |v: Option<&str>| test_platform_from_verdict(v).unwrap();
    assert_eq!(
        platform(Some("83 of 83 tests passed (PlayMode)")),
        Some("PlayMode")
    );
    assert_eq!(platform(Some("EditMode suite green")), Some("EditMode"));
    assert_eq!(platform(Some("42 of 42 tests passed")), None);
    assert_eq!(platform(None), None);
    let cmd = suite_command("/proj/Game", platform(Some("83 passed (PlayMode)")));
    assert!(cmd.contains("-projectPath \"/proj/Game\""));
    assert!(cmd.contains("-testPlatform PlayMode"));
    assert!(suite_command("/proj/Game", None).contains("<unity-editor>"));
    assert!(suite_command("/proj/Game", None).contains("-testPlatform <PlayMode|EditMode>"));
    let facts = measured();
    assert!(
        render_how_to_run(&facts).contains(&suite_command(&facts.project_root, Some("PlayMode")))
    );
}
