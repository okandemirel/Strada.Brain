//! `agents/tools/strada/generators-live-inputs.test.ts`: what the single-file generators are
//! sent, against the real path guard.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::OnceLock;

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::component_create::ComponentCreateTool;
use sb_unity::agents::tools::strada::mediator_create::MediatorCreateTool;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;

fn logger() {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        sb_log::create_logger("error", &dir.join("test.log")).unwrap();
        dir
    });
}

struct Project(TempDir);

impl Project {
    /// `installCoreLayout`.
    fn new() -> Self {
        logger();
        let dir = TempDir::new().unwrap();
        common::core::install_layout(&dir.path(), true, true);
        common::put(
            &dir.path(),
            &format!("{}/package.json", common::core::ROOT),
            r#"{"name":"com.strada.core"}"#,
        );
        Project(dir)
    }

    fn run(&self, tool: impl IToolBase + 'static, input: &str) -> ToolExecutionResult {
        common::execute(tool, input, common::context(&self.0.path())).unwrap()
    }

    fn read(&self, rel: &str) -> String {
        common::read(&self.0.path(), rel)
    }

    fn exists(&self, rel: &str) -> bool {
        Path::new(&self.0.join(rel)).exists()
    }

    fn entries(&self, rel: &str) -> Vec<String> {
        std::fs::read_dir(self.0.join(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "missing {part:?} in:\n{text}");
}

fn accepted(result: &ToolExecutionResult) {
    assert_ne!(
        result.is_error,
        Some(true),
        "refused: {}",
        common::content(result)
    );
}

// ---- an optional input the model fills with its zero value is absent --------------------------

#[test]
fn a_zero_burst_component_count_makes_a_plain_system() {
    let p = Project::new();
    let result = p.run(
        SystemCreateTool,
        r#"{"name":"Drift","path":"Assets/Systems/DriftSystem.cs","namespace":"Game.Modules.Drift","base_class":"SystemBase","burst_component_count":0,"query_components":["Heading"]}"#,
    );
    accepted(&result);
    let code = p.read("Assets/Systems/DriftSystem.cs");
    has(&code, "public class DriftSystem : SystemBase");
    assert!(!code.contains("BurstSystem<"), "{code}");
}

#[test]
fn a_null_count_and_an_empty_base_class_are_absent_too() {
    let p = Project::new();
    let result = p.run(
        SystemCreateTool,
        r#"{"name":"Tide","path":"Assets/Systems/TideSystem.cs","namespace":"Game.Modules.Tide","base_class":"","burst_component_count":null,"query_components":["Current"]}"#,
    );
    accepted(&result);
    has(
        &p.read("Assets/Systems/TideSystem.cs"),
        "public class TideSystem : SystemBase",
    );
}

#[test]
fn a_real_count_is_still_held_to_its_range_and_components() {
    let p = Project::new();
    let out_of_range = p.run(
        SystemCreateTool,
        r#"{"name":"Swarm","path":"Assets/Systems/SwarmSystem.cs","namespace":"Game","burst_component_count":5,"query_components":["A","B","C","D","E"]}"#,
    );
    assert_eq!(out_of_range.is_error, Some(true));
    has(&common::content(&out_of_range), "between 1 and 4");

    let mismatched = p.run(
        SystemCreateTool,
        r#"{"name":"Swarm","path":"Assets/Systems/SwarmSystem.cs","namespace":"Game","burst_component_count":2,"query_components":["A"]}"#,
    );
    assert_eq!(mismatched.is_error, Some(true));
    assert!(!p.exists("Assets/Systems/SwarmSystem.cs"));
}

#[test]
fn create_module_takes_an_empty_path_and_namespace_as_its_defaults() {
    let p = Project::new();
    let result = p.run(
        ModuleCreateTool,
        r#"{"name":"Harbor","path":"","namespace":""}"#,
    );
    accepted(&result);
    has(
        &p.read("Assets/Modules/HarborModule/Scripts/HarborModuleConfig.cs"),
        "namespace Game.Modules.Harbor",
    );
}

// ---- one call per generator -------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Generator {
    System,
    Component,
    Mediator,
}

impl Generator {
    fn kind(self) -> &'static str {
        match self {
            Generator::System => "system",
            Generator::Component => "component",
            Generator::Mediator => "mediator",
        }
    }

    fn run(self, p: &Project, path: &str) -> ToolExecutionResult {
        let namespace = "Game.Modules.Orbit";
        match self {
            Generator::System => p.run(
                SystemCreateTool,
                &format!(
                    r#"{{"name":"Orbit","path":"{path}","namespace":"{namespace}","query_components":["Radius"]}}"#
                ),
            ),
            Generator::Component => p.run(
                ComponentCreateTool,
                &format!(
                    r#"{{"name":"Orbit","path":"{path}","namespace":"{namespace}","fields":[{{"name":"Radius","type":"float"}}]}}"#
                ),
            ),
            Generator::Mediator => p.run(
                MediatorCreateTool,
                &format!(
                    r#"{{"name":"Orbit","view_type":"OrbitView","path":"{path}","namespace":"{namespace}"}}"#
                ),
            ),
        }
    }
}

fn creates_the_missing_parent_folders(g: Generator) {
    let p = Project::new();
    let rel = format!(
        "Assets/Modules/OrbitModule/Scripts/New/Orbit{}.cs",
        g.kind()
    );
    accepted(&g.run(&p, &rel));
    assert!(p.exists(&rel));
}

fn still_refuses_a_path_outside_the_project(g: Generator) {
    let p = Project::new();
    let outside = TempDir::new().unwrap();
    let outside_path = outside.path();
    let name = Path::new(&outside_path).file_name().unwrap();
    let result = g.run(&p, &format!("../{}/Deep/Orbit.cs", name.to_string_lossy()));
    assert_eq!(result.is_error, Some(true));
    has(
        &common::content(&result).to_lowercase(),
        "outside the project",
    );
    assert!(!Path::new(&outside.join("Deep")).exists());
}

fn refuses_a_path_without_cs(g: Generator) {
    let p = Project::new();
    std::fs::create_dir_all(p.0.join("Assets/Scripts")).unwrap();
    let result = g.run(&p, "Assets/Scripts/Orbit");
    assert_eq!(result.is_error, Some(true));
    has(&common::content(&result), ".cs");
    assert!(p.entries("Assets/Scripts").is_empty());
}

#[test]
fn create_system_creates_the_missing_parent_folders() {
    creates_the_missing_parent_folders(Generator::System);
}

#[test]
fn create_system_still_refuses_a_path_outside_the_project() {
    still_refuses_a_path_outside_the_project(Generator::System);
}

#[test]
fn create_component_creates_the_missing_parent_folders() {
    creates_the_missing_parent_folders(Generator::Component);
}

#[test]
fn create_component_still_refuses_a_path_outside_the_project() {
    still_refuses_a_path_outside_the_project(Generator::Component);
}

#[test]
fn create_mediator_creates_the_missing_parent_folders() {
    creates_the_missing_parent_folders(Generator::Mediator);
}

#[test]
fn create_mediator_still_refuses_a_path_outside_the_project() {
    still_refuses_a_path_outside_the_project(Generator::Mediator);
}

#[test]
fn create_system_refuses_a_path_without_cs() {
    refuses_a_path_without_cs(Generator::System);
}

#[test]
fn create_component_refuses_a_path_without_cs() {
    refuses_a_path_without_cs(Generator::Component);
}

#[test]
fn create_mediator_refuses_a_path_without_cs() {
    refuses_a_path_without_cs(Generator::Mediator);
}

// ---- the schema's example path is one create_module makes -------------------------------------

/// `/e\.g\.,? '([^']+)'/` of a property's description.
fn example(tool: &impl IToolBase, property: &str) -> Option<String> {
    let schema = Value::Object(tool.input_schema());
    let description = schema
        .get("properties")?
        .get(property)?
        .get("description")?
        .as_str()?
        .to_string_lossy();
    let (_, after) = description.split_once("e.g.")?;
    let after = after.strip_prefix(',').unwrap_or(after);
    let (found, _) = after.strip_prefix(" '")?.split_once('\'')?;
    Some(found.to_owned())
}

fn path_example(tool: impl IToolBase, class_name: &str) {
    let p = Project::new();
    let made = p.run(
        ModuleCreateTool,
        r#"{"name":"Combat","include_system":true,"include_view":true}"#,
    );
    accepted(&made);

    let path = example(&tool, "path").expect("the path description gives no example");
    let path = Path::new(&path);
    let folder = path.parent().unwrap().to_string_lossy().into_owned();
    assert!(
        p.exists(&folder),
        "{folder} is not a folder create_module made; it made: {:?}",
        p.entries("Assets/Modules/CombatModule/Scripts")
    );
    assert_eq!(
        path.file_name().unwrap().to_string_lossy(),
        format!("{class_name}.cs")
    );
    assert_eq!(
        example(&tool, "namespace").as_deref(),
        Some("Game.Modules.Combat")
    );
}

#[test]
fn create_system_path_example() {
    path_example(SystemCreateTool, "DamageSystem");
}

#[test]
fn create_component_path_example() {
    path_example(ComponentCreateTool, "HealthComponent");
}

#[test]
fn create_mediator_path_example() {
    path_example(MediatorCreateTool, "EnemyMediator");
}
