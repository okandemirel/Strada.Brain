//! `src/agents/autonomy/project-inventory.test.ts`

use sb_verify::agents::autonomy::project_inventory::{
    ProjectInventory, describe_project_inventory, read_project_inventory,
};
use sb_verify::unity::project_fs::{Matcher, SceneWiringIo};

/// A fake project. Paths are written POSIX here and the reader joins them with the platform's
/// separator, so every lookup normalises both sides.
struct Fake(Vec<(&'static str, &'static str)>);

fn norm(p: &str) -> String {
    p.replace('\\', "/")
}

impl SceneWiringIo for Fake {
    fn list_files(&self, _dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.0
            .iter()
            .map(|(k, _)| (*k).to_owned())
            .filter(|f| f.contains("/Assets/") && matches.is_none_or(|m| m(f)))
            .collect()
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        let path = norm(path);
        Ok(self
            .0
            .iter()
            .find(|(k, _)| *k == path)
            .map_or_else(String::new, |(_, v)| (*v).to_owned()))
    }

    fn exists(&self, path: &str) -> bool {
        let path = norm(path);
        path.ends_with("Assets") || self.0.iter().any(|(k, _)| k.starts_with(&path))
    }
}

/// `{ listFiles: () => [], readFile: () => "", exists: () => false }`
struct Nothing;

impl SceneWiringIo for Nothing {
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

fn project() -> Fake {
    Fake(vec![
        (
            "/p/Assets/Modules/Harbor/Scripts/HarborModuleConfig.cs",
            "public class HarborModuleConfig : ModuleConfig { }",
        ),
        (
            "/p/Assets/Modules/Harbor/Scripts/BeamService.cs",
            "public class BeamService : IBeamService { }",
        ),
        (
            "/p/Assets/Modules/Tide/Scripts/TideModuleConfig.cs",
            "public class TideModuleConfig : StradaModuleConfig { }",
        ),
        ("/p/Assets/Scenes/Harbor.unity", "GameObject:"),
        ("/p/Assets/Scenes/Sandbox.unity", "GameObject:"),
        (
            "/p/ProjectSettings/EditorBuildSettings.asset",
            "  - enabled: 1\n    path: Assets/Scenes/Harbor.unity\n  - enabled: 0\n    path: Assets/Scenes/Sandbox.unity\n",
        ),
    ])
}

fn read(io: &dyn SceneWiringIo) -> ProjectInventory {
    read_project_inventory("/p", Some(io)).expect("inventory")
}

fn describe(io: &dyn SceneWiringIo) -> Option<String> {
    describe_project_inventory("/p", Some(io)).expect("describe")
}

#[test]
fn names_the_modules_services_and_scenes_the_tree_holds() {
    let inv = read(&project());

    assert!(inv.measured);
    assert_eq!(inv.modules, ["Harbor", "Tide"]);
    assert_eq!(inv.services, ["BeamService"]);
    assert_eq!(
        inv.scenes,
        ["Assets/Scenes/Harbor.unity", "Assets/Scenes/Sandbox.unity"]
    );
    assert_eq!(inv.script_count, 3);
}

#[test]
fn names_only_the_scenes_the_build_actually_opens() {
    assert_eq!(
        read(&project()).shipped_scenes,
        ["Assets/Scenes/Harbor.unity"]
    );
}

#[test]
fn says_it_measured_nothing_when_the_project_has_no_assets() {
    assert!(!read(&Nothing).measured);
    assert_eq!(describe(&Nothing), None);
}

#[test]
fn has_nothing_to_say_about_an_empty_project() {
    assert_eq!(describe(&Fake(vec![("/p/Assets/.keep", "")])), None);
}

#[test]
fn gives_the_planner_the_facts_and_the_rule_they_serve() {
    let said = describe(&project()).unwrap_or_default();

    for needle in [
        "WHAT THIS PROJECT ALREADY HAS",
        "measured from the tree just now",
        "modules: Harbor, Tide",
        "services: BeamService",
        "the build opens Assets/Scenes/Harbor.unity",
        "planned as a CHANGE to that file",
        "Adding a second module",
    ] {
        assert!(said.contains(needle), "missing {needle:?} in:\n{said}");
    }
}

#[test]
fn says_plainly_when_no_scene_is_enabled_in_the_build() {
    let said = describe(&Fake(vec![
        (
            "/p/Assets/Modules/Harbor/Scripts/HarborModuleConfig.cs",
            "public class HarborModuleConfig : ModuleConfig { }",
        ),
        ("/p/Assets/Scenes/Harbor.unity", "GameObject:"),
    ]))
    .unwrap_or_default();

    assert!(said.contains("none enabled in the build"), "{said}");
}
