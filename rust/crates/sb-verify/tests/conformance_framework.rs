//! `framework-bypass.test.ts` and `unregistered-service.test.ts` (`agents/autonomy/`): the
//! rules over an invented listing, and the gates the guard raises from them.

#![allow(clippy::unwrap_used)]

mod conformance_common;

use conformance_common::*;
use sb_verify::agents::autonomy::scene_wiring::{Matcher, SceneWiringIo};

/// A project that exists only as a file listing.
struct Listing(Vec<(String, String)>);

impl SceneWiringIo for Listing {
    fn list_files(&self, _dir: &str, _matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.0.iter().map(|(k, _)| k.clone()).collect()
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        Ok(self
            .0
            .iter()
            .find(|(k, _)| k == path)
            .map_or_else(String::new, |(_, v)| v.clone()))
    }

    fn exists(&self, _path: &str) -> bool {
        true
    }
}

fn io(files: &[(&str, &str)]) -> Listing {
    Listing(
        files
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

fn events(n: usize) -> String {
    let lines: Vec<String> = (0..n)
        .map(|i| format!("public event Action Thing{i};"))
        .collect();
    lines.join("\n")
}

struct Game {
    root: TempDir,
    config: String,
    service: String,
}

impl Game {
    /// What the guard says after a run that wrote the config and the service.
    fn prompt_after_writing(&self) -> String {
        let guard = guard_for(&self.root);
        wrote(&guard, &self.config);
        wrote(&guard, &self.service);
        prompt(&guard)
    }
}

/// An assembled, rendering game: module, view, service, prefab and a scene with a camera.
fn module_game(
    name: &str,
    config_body: &str,
    view: &str,
    service: (&str, &str),
    prefab: &str,
) -> Game {
    let root = root();
    let dir = format!("Assets/Modules/{name}Module");
    let config = write(
        &root,
        &format!("{dir}/Scripts/{name}ModuleConfig.cs"),
        config_body,
    );
    write(
        &root,
        &format!("{dir}/Scripts/{name}.asmdef"),
        format!("{{\"name\":\"{name}\"}}"),
    );
    write(
        &root,
        &format!("{dir}/Scripts/{view}.cs"),
        format!("public class {view} : MonoBehaviour {{}}"),
    );
    let service = write(&root, &format!("{dir}/Scripts/{}", service.0), service.1);
    write(
        &root,
        &format!("{dir}/{name}ModuleConfig.asset"),
        "%YAML 1.1",
    );
    write(
        &root,
        &format!("{dir}/Prefabs/{prefab}.prefab"),
        "GameObject:",
    );
    scene(
        &root,
        name,
        "Camera:\n  m_Enabled: 1\n  _gameConfig: {fileID: 11400000, guid: abc}",
    );
    Game {
        root,
        config,
        service,
    }
}

mod framework_bypass {
    use sb_verify::agents::autonomy::scene_wiring::{FrameworkBypass, assess_framework_bypass};

    use super::*;

    const GATE: &str = "[STRADA REIMPLEMENTED]";

    fn assess(files: &[(&str, &str)]) -> Vec<FrameworkBypass> {
        assess_framework_bypass("/p", Some(&io(files)), None).unwrap()
    }

    fn logs(n: usize) -> String {
        let lines: Vec<String> = (0..n).map(|i| format!("Debug.Log(\"x{i}\");")).collect();
        lines.join("\n")
    }

    #[test]
    fn names_hand_rolled_events_when_the_bus_went_untouched() {
        let found = assess(&[("/p/Assets/A.cs", &events(6))]);
        assert_eq!(found.len(), 1);
        has(&found[0].what, "events");
        assert_eq!(found[0].count, 6);
        has(&found[0].instead, "Communication");
    }

    #[test]
    fn says_nothing_once_the_project_actually_uses_the_bus() {
        let found = assess(&[
            ("/p/Assets/A.cs", &events(6)),
            ("/p/Assets/B.cs", "_bus.Publish(new Thing());"),
        ]);
        assert!(!found.iter().any(|f| f.what.contains("events")));
    }

    #[test]
    fn names_debug_log_only_when_strada_log_is_nowhere() {
        let with_strada = assess(&[
            ("/p/Assets/A.cs", &logs(12)),
            (
                "/p/Assets/B.cs",
                "StradaLog.LogWarning(\"x\", LogModule.Modules);",
            ),
        ]);
        let without = assess(&[("/p/Assets/A.cs", &logs(12))]);
        assert_eq!(with_strada.len(), 0);
        has(&without[0].instead, "StradaLog");
    }

    #[test]
    fn names_a_service_locator_fallback_standing_beside_inject() {
        let found = assess(&[(
            "/p/Assets/A.cs",
            "[Inject] private IWeatherService _weather;\nif (_weather == null) GameBootstrapper.Services?.TryGet(out _weather);\nif (_almanac == null) GameBootstrapper.Services?.TryGet(out _almanac);",
        )]);
        let hit = found
            .iter()
            .find(|f| f.what.contains("service-locator"))
            .unwrap();
        assert_eq!(hit.count, 2);
        has(&hit.instead, "StradaWiring");
    }

    #[test]
    fn lets_a_single_locator_lookup_pass_which_is_not_a_pattern() {
        let found = assess(&[(
            "/p/Assets/A.cs",
            "GameBootstrapper.Services?.TryGet(out _one);",
        )]);
        assert!(!found.iter().any(|f| f.what.contains("service-locator")));
    }

    #[test]
    fn ignores_a_handful_which_is_not_a_pattern() {
        assert_eq!(assess(&[("/p/Assets/A.cs", &events(2))]).len(), 0);
        assert_eq!(assess(&[("/p/Assets/A.cs", &logs(3))]).len(), 0);
    }

    #[test]
    fn does_not_count_tests_which_may_legitimately_log_and_stub() {
        let found = assess(&[("/p/Assets/Tests/Runtime/T.cs", &logs(30))]);
        assert_eq!(found.len(), 0);
    }

    /// An assembled, rendering game that still wrote its own event system.
    fn project() -> Game {
        module_game(
            "Apiary",
            "public class ApiaryModuleConfig : ModuleConfig {}",
            "HiveView",
            ("ApiaryService.cs", &events(8)),
            "Hive",
        )
    }

    #[test]
    fn names_the_rendering_problem_too_instead_of_hiding_it_behind_this_one() {
        let prompt = project().prompt_after_writing();
        // This project HAS a view, so only the bypass is open.
        has(&prompt, GATE);
        lacks(&prompt, "Also still true");
    }

    #[test]
    fn blocks_a_run_that_reimplemented_a_subsystem_counting_what_it_wrote() {
        let prompt = project().prompt_after_writing();
        has(&prompt, GATE);
        has(&prompt, "8 hand-rolled C# events");
        has(&prompt, "Communication");
        has(&prompt, "not a style note");
    }

    #[test]
    fn says_nothing_to_a_run_that_wrote_no_project_code() {
        let game = project();
        lacks(&prompt(&guard_for(&game.root)), GATE);
    }
}

mod unregistered_service {
    use sb_verify::agents::autonomy::scene_wiring::{
        SCENE_WALK_BUDGET, UnregisteredService, assess_unregistered_services,
    };

    use super::*;

    const GATE: &str = "[STRADA SERVICE UNREGISTERED]";

    fn assess_io(io: &dyn SceneWiringIo) -> Vec<UnregisteredService> {
        assess_unregistered_services("/p", Some(io), None).unwrap()
    }

    fn assess(files: &[(&str, &str)]) -> Vec<UnregisteredService> {
        assess_io(&io(files))
    }

    fn names(found: &[UnregisteredService]) -> Vec<&str> {
        found.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn names_a_service_no_file_registers() {
        let found = assess(&[(
            "/p/Assets/Game/BeamService.cs",
            "public class BeamService : IBeamService { }",
        )]);
        assert_eq!(names(&found), ["BeamService"]);
        assert_eq!(found[0].file, "Assets/Game/BeamService.cs");
    }

    #[test]
    fn says_nothing_about_a_service_a_module_config_registers_by_interface_or_alone() {
        let found = assess(&[
            (
                "/p/Assets/Game/BeamService.cs",
                "public class BeamService : IBeamService { }",
            ),
            (
                "/p/Assets/Game/LaneService.cs",
                "public sealed class LaneService { }",
            ),
            (
                "/p/Assets/Game/HarborModuleConfig.cs",
                "public class HarborModuleConfig : ModuleConfig {\n  public override void Configure(IContainerBuilder builder) {\n    builder.RegisterService<IBeamService, BeamService>();\n    builder.RegisterService<global::Game.Modules.Harbor.LaneService>();\n  }\n}",
            ),
        ]);
        assert!(found.is_empty(), "{:?}", names(&found));
    }

    #[test]
    fn takes_an_auto_register_attribute_as_the_registration_it_is() {
        let found = assess(&[(
            "/p/Assets/Game/BeamService.cs",
            "[AutoRegisterService]\npublic class BeamService { }",
        )]);
        assert!(found.is_empty());
    }

    #[test]
    fn does_not_ask_an_abstract_service_to_be_registered() {
        let found = assess(&[(
            "/p/Assets/Game/BaseService.cs",
            "public abstract class BaseService { }",
        )]);
        assert!(found.is_empty());
    }

    #[test]
    fn reads_a_test_for_the_registration_it_holds_but_never_judges_one_as_a_declaration() {
        let found = assess(&[
            (
                "/p/Assets/Game/BeamService.cs",
                "public class BeamService { }",
            ),
            (
                "/p/Assets/Tests/FakeService.cs",
                "public class FakeService { }\nvoid Boot(IContainerBuilder b) { b.RegisterService<BeamService>(); }",
            ),
        ]);
        assert!(found.is_empty(), "{:?}", names(&found));
    }

    #[test]
    fn judges_only_what_the_agent_authored() {
        let files = io(&[
            (
                "/p/Assets/Game/BeamService.cs",
                "public class BeamService { }",
            ),
            (
                "/p/Assets/Imported/VendorService.cs",
                "public class VendorService { }",
            ),
        ]);
        let authored = |f: &str| f.contains("/Game/");
        let found = assess_unregistered_services("/p", Some(&files), Some(&authored)).unwrap();
        assert_eq!(names(&found), ["BeamService"]);
    }

    #[test]
    fn stays_silent_when_a_file_it_cannot_read_might_hold_the_registration() {
        struct Unreadable;
        impl SceneWiringIo for Unreadable {
            fn list_files(&self, _dir: &str, _matches: Option<&Matcher<'_>>) -> Vec<String> {
                vec![
                    "/p/Assets/Game/BeamService.cs".to_owned(),
                    "/p/Assets/Game/Boot.cs".to_owned(),
                ]
            }

            fn read_file(&self, path: &str) -> std::io::Result<String> {
                if path.ends_with("Boot.cs") {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                Ok("public class BeamService { }".to_owned())
            }

            fn exists(&self, _path: &str) -> bool {
                true
            }
        }
        assert!(assess_io(&Unreadable).is_empty());
    }

    #[test]
    fn does_not_take_a_comment_or_a_string_for_a_registration() {
        let found = assess(&[
            (
                "/p/Assets/Game/BeamService.cs",
                "public class BeamService { }",
            ),
            (
                "/p/Assets/Game/Notes.cs",
                "// builder.RegisterService<BeamService>();\nconst string todo = \"RegisterService<BeamService>()\";",
            ),
        ]);
        assert_eq!(names(&found), ["BeamService"]);
    }

    #[test]
    fn says_nothing_when_the_project_has_no_assets_folder() {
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
        assert!(assess_io(&Nothing).is_empty());
    }

    /// An assembled, rendering game with one service in a module.
    fn project(config_body: &str) -> Game {
        module_game(
            "Harbor",
            config_body,
            "BeamView",
            (
                "BeamService.cs",
                "public class BeamService : IBeamService { public bool Lit; }",
            ),
            "Beam",
        )
    }

    const BARE_CONFIG: &str = "public class HarborModuleConfig : ModuleConfig {}";

    #[test]
    fn names_the_service_its_file_and_the_line_that_registers_it() {
        let prompt = project(BARE_CONFIG).prompt_after_writing();
        has(&prompt, GATE);
        has(&prompt, "BeamService");
        has(&prompt, "BeamService.cs");
        has(
            &prompt,
            "builder.RegisterService<IBeamService, BeamService>()",
        );
        has(&prompt, "ModuleConfig.Configure");
    }

    #[test]
    fn says_nothing_once_the_module_config_registers_it() {
        let game = project(
            "public class HarborModuleConfig : ModuleConfig {\n  public override void Configure(IContainerBuilder builder) {\n    builder.RegisterService<IBeamService, BeamService>();\n  }\n}",
        );
        lacks(&game.prompt_after_writing(), GATE);
    }

    #[test]
    fn says_nothing_to_a_run_that_wrote_no_project_code() {
        let game = project(BARE_CONFIG);
        lacks(&prompt(&guard_for(&game.root)), GATE);
    }

    #[test]
    fn is_written_with_forward_slashes_whatever_the_platform_separates_with() {
        let found = assess(&[(
            "/p/Assets/Modules/Harbor/Scripts/BeamService.cs",
            "public class BeamService { }",
        )]);
        assert_eq!(
            found[0].file,
            "Assets/Modules/Harbor/Scripts/BeamService.cs"
        );
        lacks(&found[0].file, "\\");
    }

    #[test]
    fn accuses_nobody_when_the_listing_hit_its_budget() {
        // The file that registers the service may be the one the walk never reached.
        let mut files: Vec<(String, String)> = (0..SCENE_WALK_BUDGET)
            .map(|i| {
                (
                    format!("/p/Assets/Filler{i}.cs"),
                    "public class Filler { }".to_owned(),
                )
            })
            .collect();
        files.push((
            "/p/Assets/BeamService.cs".to_owned(),
            "public class BeamService { }".to_owned(),
        ));
        assert!(assess_io(&Listing(files)).is_empty());
    }
}
