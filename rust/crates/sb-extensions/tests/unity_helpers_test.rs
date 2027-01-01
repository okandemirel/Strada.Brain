//! `skills/bundled/unity-helpers/unity-helpers.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use ext2::{Project, call, file_tool, on_runtime, strings_input};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;

async fn run(name: &str, directory: Option<&str>, context: ToolContext) -> (String, bool) {
    let input: Vec<(&str, &str)> = directory.map(|d| ("directory", d)).into_iter().collect();
    let (content, error) = call(&file_tool(name), strings_input(&input), context).await;
    // `path.relative` gives `\\` on Windows; the lists are compared with `/`.
    if cfg!(windows) && content.starts_with("Found") {
        return (content.replace('\\', "/"), error);
    }
    (content, error)
}

async fn scripts(world: &Project, directory: &str) -> (String, bool) {
    run("unity_find_scripts", Some(directory), world.context()).await
}

async fn scenes(world: &Project, directory: &str) -> (String, bool) {
    run("unity_list_scenes", Some(directory), world.context()).await
}

fn touch(world: &Project, files: &[&str]) {
    for file in files {
        world.put(file, "");
    }
}

#[test]
fn find_scripts_returns_error_when_directory_parameter_is_missing() {
    on_runtime(async {
        let context = Project::default().context();
        let (content, error) = run("unity_find_scripts", None, context).await;
        assert!(content.contains("Error") && content.contains("directory") && error);
    });
}

#[test]
fn finds_cs_files_in_a_flat_directory() {
    on_runtime(async {
        let world = Project::default();
        touch(&world, &["Player.cs", "README.md", "Enemy.cs"]);
        let (content, _) = scripts(&world, ".").await;
        assert!(content.contains("Found 2 script(s)"));
        assert!(content.contains("Player.cs") && content.contains("Enemy.cs"));
    });
}

#[test]
fn finds_cs_files_recursively_in_nested_directories() {
    on_runtime(async {
        let world = Project::default();
        touch(
            &world,
            &["Main.cs", "Scripts/Utils.cs", "Scripts/Player/Movement.cs"],
        );
        let (content, _) = scripts(&world, ".").await;
        assert!(content.contains("Found 3 script(s)") && content.contains("Main.cs"));
        assert!(content.contains("Scripts/Utils.cs"));
        assert!(content.contains("Scripts/Player/Movement.cs"));
    });
}

#[test]
fn lists_paths_relative_to_the_directory_searched() {
    on_runtime(async {
        let world = Project::default();
        touch(&world, &["Assets/Scripts/Game.cs"]);
        let (content, _) = scripts(&world, "Assets").await;
        assert_eq!(content, "Found 1 script(s):\nScripts/Game.cs");
    });
}

#[test]
fn returns_message_when_no_cs_files_found() {
    on_runtime(async {
        let world = Project::default();
        touch(&world, &["readme.txt"]);
        assert_eq!(scripts(&world, ".").await.0, "No .cs files found.");
    });
}

#[test]
fn list_scenes_returns_error_when_directory_parameter_is_missing() {
    on_runtime(async {
        let context = Project::default().context();
        let (content, error) = run("unity_list_scenes", None, context).await;
        assert!(content.contains("Error") && content.contains("directory") && error);
    });
}

#[test]
fn finds_unity_scene_files_recursively() {
    on_runtime(async {
        let world = Project::default();
        touch(
            &world,
            &[
                "Scenes/Main.unity",
                "Scenes/Levels/Level1.unity",
                "Scenes/Levels/Level2.unity",
                "Scripts/Player.cs",
            ],
        );
        let (content, _) = scenes(&world, ".").await;
        assert!(content.contains("Found 3 scene(s)"));
        for scene in [
            "Scenes/Main.unity",
            "Scenes/Levels/Level1.unity",
            "Scenes/Levels/Level2.unity",
        ] {
            assert!(content.contains(scene), "{content}");
        }
    });
}

#[test]
fn returns_message_when_no_unity_files_found() {
    on_runtime(async {
        let world = Project::default();
        touch(&world, &["Player.cs"]);
        assert_eq!(scenes(&world, ".").await.0, "No .unity scene files found.");
    });
}

#[test]
fn resolves_dot_against_the_project_root_not_the_process_working_directory() {
    on_runtime(async {
        let world = Project::default();
        touch(&world, &["OnlyInProject.cs"]);
        assert_eq!(
            scripts(&world, ".").await.0,
            "Found 1 script(s):\nOnlyInProject.cs"
        );
    });
}

#[test]
fn refuses_directories_outside_the_project_including_through_a_symlink() {
    on_runtime(async {
        let world = Project::default();
        world.put_at(&world.outside, "Secret.cs", "");
        world.link(&world.outside, "linked");
        for directory in [world.outside.as_str(), "..", "linked", "/etc"] {
            let (content, error) = scripts(&world, directory).await;
            assert!(
                content.contains("outside the project directory"),
                "{directory}"
            );
            assert!(error, "{directory}");
        }
    });
}

#[test]
fn never_lists_files_reached_through_a_symlink_or_under_a_sensitive_directory() {
    on_runtime(async {
        let world = Project::default();
        touch(
            &world,
            &["Game.cs", ".ssh/Key.cs", "node_modules/pkg/Dep.cs"],
        );
        let secret = world.put_at(&world.outside, "Secret.cs", "");
        world.put_at(&world.outside, "Hidden.unity", "");
        world.link(&world.outside, "linked");
        world.link(&secret, "Linked.cs");
        assert_eq!(scripts(&world, ".").await.0, "Found 1 script(s):\nGame.cs");
        assert_eq!(scenes(&world, ".").await.0, "No .unity scene files found.");
        let (content, _) = scripts(&world, ".ssh").await;
        assert!(content.contains("sensitive files is not permitted"));
    });
}

#[test]
fn rejects_path_with_null_byte() {
    on_runtime(async {
        let (content, error) = scripts(&Project::default(), "Assets\0evil").await;
        assert!(content.contains("Error") && content.contains("invalid characters") && error);
    });
}

#[test]
fn refuses_without_a_project_directory() {
    on_runtime(async {
        let context = ToolContext {
            project_path: String::new(),
            ..Project::default().context()
        };
        let (content, error) = run("unity_find_scripts", Some("."), context).await;
        assert!(content.contains("No project directory") && error);
    });
}
