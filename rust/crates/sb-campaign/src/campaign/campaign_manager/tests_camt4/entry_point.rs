//! `src/campaign/delivery-entry-point.test.ts`: a delivery report that names no entry scene
//! leaves the reader to guess which enabled scene is the game.

use super::{Rig, run_test, write};

fn scene(objects: usize) -> String {
    vec!["GameObject:\n  m_Name: X"; objects].join("\n")
}

fn described(rig: &Rig) -> String {
    rig.manager()
        .describe_entry_point()
        .unwrap()
        .to_string_lossy()
}

#[test]
fn names_the_scene_the_build_opens_the_richer_one_beside_it_and_the_scaffolding() {
    run_test(async {
        let rig = Rig::new("");
        write(rig.path("Assets/Scenes/Concourse.unity"), &scene(26));
        write(rig.path("Assets/Scenes/TideSandbox.unity"), &scene(6));
        write(rig.path("Assets/InitTestScene-abc.unity"), &scene(2));
        write(
            rig.path("ProjectSettings/EditorBuildSettings.asset"),
            &[
                "  - enabled: 1",
                "    path: Assets/Scenes/TideSandbox.unity",
                "  - enabled: 1",
                "    path: Assets/Scenes/Concourse.unity",
                "  - enabled: 1",
                "    path: Assets/InitTestScene-abc.unity",
                "  - enabled: 0",
                "    path: Assets/Scenes/Disabled.unity",
            ]
            .join("\n"),
        );

        let text = described(&rig);

        assert!(text.contains("How to run it"));
        // The build opens TideSandbox (index 0), and Concourse is named beside it.
        assert!(text.contains("Assets/Scenes/TideSandbox.unity"));
        assert!(text.contains("FIRST enabled scene"));
        assert!(text.contains("Concourse.unity"));
        assert!(text.contains("26 objects"));
        assert!(text.contains("verification scaffolding"));
    });
}

#[test]
fn says_it_could_not_measure_rather_than_guessing_or_going_silent() {
    run_test(async {
        let rig = Rig::new("");

        let text = described(&rig);

        assert!(text.contains("could not be measured"));
        assert!(text.contains("EditorBuildSettings.asset"));
        assert!(!text.contains("press Play"));
    });
}
