//! Port of `intelligence/strada-analyzer.test.ts`, over real files where the original
//! stubs `glob` and `readFile`.

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use fw_support::*;
use sb_codeintel::intelligence::strada_analyzer::{StradaAnalyzer, format_analysis};
use sb_contracts::intelligence::strada_analyzer::*;
use sb_replay::TempDir;

fn analyze_project(dir: &TempDir) -> StradaProjectAnalysis {
    // The logger is the process's: one analysis at a time.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    sb_log::create_logger("info", "/dev/null").unwrap();
    let analyzer = StradaAnalyzer::new(real_root(dir));
    let found = Rc::new(RefCell::new(None));
    let out = Rc::clone(&found);
    run(async move {
        *out.borrow_mut() = Some(analyzer.analyze().await.unwrap());
    });
    found.take().unwrap()
}

fn analyze(files: &[(&str, &str)]) -> StradaProjectAnalysis {
    let dir = TempDir::new().unwrap();
    for (name, content) in files {
        write(&dir.join(name).to_string(), content);
    }
    analyze_project(&dir)
}

#[test]
fn finds_modules_from_module_config_base_class() {
    let result = analyze(&[(
        "CombatModuleConfig.cs",
        "
namespace Game.Combat
{
    public class CombatModuleConfig : ModuleConfig
    {
    }
}
",
    )]);
    assert_eq!(result.modules.len(), 1);
    assert_eq!(result.modules[0].name, "Combat");
    assert_eq!(result.modules[0].class_name, "CombatModuleConfig");
}

#[test]
fn finds_systems_inheriting_system_base() {
    let result = analyze(&[(
        "CombatSystem.cs",
        "
namespace Game.Combat
{
    public class CombatSystem : SystemBase
    {
        public override void OnUpdate(float deltaTime) {}
    }
}
",
    )]);
    assert_eq!(result.systems.len(), 1);
    assert_eq!(result.systems[0].name, "CombatSystem");
}

#[test]
fn finds_systems_inheriting_generic_burst_system() {
    let result = analyze(&[(
        "MovementBurstSystem.cs",
        "
namespace Game.Combat
{
    public class MovementBurstSystem : BurstSystem<MovementBurstSystemJob, PositionComponent, VelocityComponent>
    {
        protected override MovementBurstSystemJob CreateJob(float deltaTime) => default;
    }
}
",
    )]);
    assert_eq!(result.systems.len(), 1);
    assert_eq!(result.systems[0].name, "MovementBurstSystem");
    assert!(
        result.systems[0]
            .base_class
            .contains("BurstSystem<MovementBurstSystemJob")
    );
}

#[test]
fn skips_abstract_systems() {
    let result = analyze(&[(
        "Base.cs",
        "
public abstract class BaseGameSystem : SystemBase
{
}
",
    )]);
    assert_eq!(result.systems.len(), 0);
}

#[test]
fn finds_components_i_component_structs() {
    let result = analyze(&[(
        "Health.cs",
        "
public struct Health : IComponent
{
    public float Current;
}
",
    )]);
    assert_eq!(result.components.len(), 1);
    assert_eq!(result.components[0].name, "Health");
}

#[test]
fn detects_readonly_components() {
    let result = analyze(&[(
        "Tag.cs",
        "
public readonly struct TagComponent : IComponent
{
}
",
    )]);
    assert!(result.components[0].is_readonly);
}

#[test]
fn finds_services_i_prefix_interface_implementations() {
    let result = analyze(&[(
        "CombatService.cs",
        "
public class CombatService : ICombatService
{
}
",
    )]);
    assert_eq!(result.services.len(), 1);
    assert_eq!(result.services[0].interface_name, "ICombatService");
    assert_eq!(result.services[0].implementation_name, "CombatService");
}

#[test]
fn finds_mediators_with_entity_mediator_t() {
    let result = analyze(&[(
        "PlayerMediator.cs",
        "
public class PlayerMediator : EntityMediator<PlayerView>
{
}
",
    )]);
    assert_eq!(result.mediators.len(), 1);
    assert_eq!(result.mediators[0].name, "PlayerMediator");
    assert_eq!(result.mediators[0].view_type, "PlayerView");
}

#[test]
fn finds_controllers_with_controller_t() {
    let result = analyze(&[(
        "GameController.cs",
        "
public class GameController : Controller<GameModel>
{
}
",
    )]);
    assert_eq!(result.controllers.len(), 1);
    assert_eq!(result.controllers[0].name, "GameController");
    assert_eq!(result.controllers[0].model_type, "GameModel");
}

#[test]
fn scans_event_usage_publish_subscribe() {
    let result = analyze(&[(
        "EventUser.cs",
        "
public class EventUser : SystemBase
{
    public override void OnUpdate(float dt)
    {
        eventBus.Publish<DamageEvent>(new DamageEvent());
        eventBus.Subscribe<HealthChangedEvent>(OnHealthChanged);
    }
}
",
    )]);
    assert!(result.events.len() >= 2);
    let action = |name: &str| {
        result
            .events
            .iter()
            .find(|e| e.event_type == name)
            .map(|e| e.action)
    };
    assert_eq!(action("DamageEvent"), Some(EventAction::Publish));
    assert_eq!(action("HealthChangedEvent"), Some(EventAction::Subscribe));
}

#[test]
fn skips_files_exceeding_1_mb() {
    let huge = "x".repeat(1024 * 1024 + 1);
    let result = analyze(&[("huge.cs", &huge)]);
    assert_eq!(result.modules.len(), 0);
    assert_eq!(result.systems.len(), 0);
}

#[test]
fn reports_cs_file_count() {
    let result = analyze(&[
        ("a.cs", "class A {}"),
        ("b.cs", "class A {}"),
        ("c.cs", "class A {}"),
    ]);
    assert_eq!(result.cs_file_count, 3.0);
}

// ─── formatAnalysis ─────────────────────────────────────────────────────────

fn empty_analysis() -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: Vec::new(),
        systems: Vec::new(),
        components: Vec::new(),
        services: Vec::new(),
        mediators: Vec::new(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: Vec::new(),
        cs_file_count: 0.0,
        analyzed_file_count: 0.0,
        skipped_files: Vec::new(),
        analyzed_at: EPOCH_2026,
    }
}

#[test]
fn formats_analysis_with_all_sections() {
    let owned = str::to_owned;
    let event = |action, file: &str, line, class: &str| EventUsage {
        event_type: owned("Damage"),
        action,
        file_path: owned(file),
        line_number: line,
        class_name: owned(class),
    };
    let analysis = StradaProjectAnalysis {
        modules: vec![ModuleInfo {
            name: owned("Combat"),
            class_name: owned("CombatModuleConfig"),
            file_path: owned("Combat.cs"),
            namespace: owned("Game"),
            systems: Vec::new(),
            services: Vec::new(),
            dependencies: Vec::new(),
            line_number: 1.0,
        }],
        systems: vec![SystemInfo {
            name: owned("CombatSystem"),
            file_path: owned("CombatSystem.cs"),
            namespace: owned("Game"),
            base_class: owned("SystemBase"),
            line_number: 5.0,
        }],
        components: vec![ComponentInfo {
            name: owned("Health"),
            file_path: owned("Health.cs"),
            namespace: owned("Game"),
            is_readonly: false,
            line_number: 1.0,
        }],
        services: vec![ServiceInfo {
            interface_name: owned("ICombatService"),
            implementation_name: owned("CombatService"),
            interface_file: String::new(),
            implementation_file: owned("CombatService.cs"),
            namespace: owned("Game"),
        }],
        mediators: vec![MediatorInfo {
            name: owned("PlayerMediator"),
            view_type: owned("PlayerView"),
            file_path: owned("PM.cs"),
            namespace: owned("Game"),
            line_number: 1.0,
        }],
        controllers: vec![ControllerInfo {
            name: owned("GameCtrl"),
            model_type: owned("GameModel"),
            file_path: owned("GC.cs"),
            namespace: owned("Game"),
            line_number: 1.0,
        }],
        events: vec![
            event(EventAction::Publish, "A.cs", 10.0, "A"),
            event(EventAction::Subscribe, "B.cs", 5.0, "B"),
        ],
        asmdefs: vec![AsmdefInfo {
            name: owned("Game.Combat"),
            file_path: owned("Game.Combat.asmdef"),
            root_namespace: owned("Game.Combat"),
            references: vec![owned("Game.Core")],
        }],
        prefabs: vec![PrefabInfo {
            name: owned("Player"),
            file_path: owned("Player.prefab"),
            script_guids: vec![owned("abc123def456abc123def456abc123de")],
        }],
        scenes: vec![SceneInfo {
            name: owned("MainScene"),
            file_path: owned("MainScene.unity"),
            root_object_count: 42.0,
        }],
        cs_file_count: 50.0,
        analyzed_file_count: 50.0,
        analyzed_at: 1_768_471_200_000.0,
        ..empty_analysis()
    };

    let output = format_analysis(&analysis);
    for part in [
        "Strada Project Analysis",
        "Modules (1)",
        "ECS Systems (1)",
        "ECS Components (1)",
        "DI Services (1)",
        "Entity Mediators (1)",
        "Controllers (1)",
        "Assembly Definitions (1)",
        "Game.Combat",
        "Namespace: Game.Combat",
        "References: Game.Core",
        "Prefabs (1)",
        "Player (1 scripts)",
        "Scenes (1)",
        "MainScene (42 root objects)",
        "EventBus Usage",
        "C# Files: 50",
    ] {
        assert!(output.contains(part), "{part}");
    }
}

#[test]
fn handles_empty_analysis() {
    let output = format_analysis(&empty_analysis());
    assert!(output.contains("Strada Project Analysis"));
    assert!(output.contains("C# Files: 0"));
}

// ─── The files that were not analyzed ───────────────────────────────────────

const SMALL: &str = "
namespace Game.Combat
{
    public class CombatSystem : SystemBase
    {
        public override void OnUpdate(float deltaTime) {}
    }
}
";

/// A file that even root may not read.
fn unreadable(path: &str) {
    write(path, SMALL);
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o000);
    std::fs::set_permissions(path, mode).unwrap();
    if std::fs::File::open(path).is_ok() {
        // Root reads past the mode, but not past that of a write-only kernel setting.
        std::fs::remove_file(path).unwrap();
        std::os::unix::fs::symlink("/proc/sys/vm/compact_memory", path).unwrap();
    }
}

#[test]
fn counts_and_names_an_oversized_file_instead_of_dropping_it() {
    let huge = "x".repeat(1024 * 1024 + 1);
    let result = analyze(&[("Huge.cs", &huge), ("Combat.cs", SMALL)]);

    assert_eq!(result.cs_file_count, 2.0);
    assert_eq!(result.analyzed_file_count, 1.0);
    assert_eq!(result.skipped_files.len(), 1);
    assert_eq!(result.skipped_files[0].file_path, "Huge.cs");
    let reason = &result.skipped_files[0].reason;
    assert!(
        reason.contains("1MB") || reason.contains("1048576"),
        "{reason}"
    );
    assert_eq!(result.systems.len(), 1);

    let output = format_analysis(&result);
    assert!(output.contains("Files Analyzed: 1 of 2"));
    assert!(output.contains("Files Skipped (not analyzed): 1"));
    assert!(output.contains("Huge.cs"));
}

#[test]
fn reports_an_unreadable_file_as_skipped_rather_than_as_analyzed() {
    let dir = TempDir::new().unwrap();
    unreadable(&dir.join("Locked.cs").to_string());
    write(&dir.join("Combat.cs").to_string(), SMALL);

    let result = analyze_project(&dir);

    assert_eq!(result.cs_file_count, 2.0);
    assert_eq!(result.analyzed_file_count, 1.0);
    let skipped: Vec<_> = result
        .skipped_files
        .iter()
        .map(|s| s.file_path.as_str())
        .collect();
    assert_eq!(skipped, ["Locked.cs"]);
    assert!(result.skipped_files[0].reason.contains("EACCES"));

    let output = format_analysis(&result);
    assert!(output.contains("Files Analyzed: 1 of 2"));
    assert!(output.contains("Locked.cs"));
}

#[test]
fn says_nothing_about_skipped_files_when_every_file_was_analyzed() {
    let result = analyze(&[("Combat.cs", SMALL)]);

    assert_eq!(result.skipped_files, []);
    assert_eq!(result.analyzed_file_count, 1.0);
    let output = format_analysis(&result);
    assert!(output.contains("Files Analyzed: 1 of 1"));
    assert!(!output.contains("Skipped"));
}
