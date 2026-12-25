//! `agents/tools/strada/generators-keep-existing.test.ts`: a generator never lays a stub over
//! code that is there.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::OnceLock;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::component_create::ComponentCreateTool;
use sb_unity::agents::tools::strada::mediator_create::MediatorCreateTool;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;

const MODULE: &str = "Assets/Modules/QuarryModule";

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
    fn new() -> Self {
        logger();
        let dir = TempDir::new().unwrap();
        common::core::install_declaration(&dir.path());
        // Every real checkout carries its package.json, as the original's fixture writes it.
        common::put(
            &dir.path(),
            &format!("{}/package.json", common::core::ROOT),
            r#"{"name":"com.strada.core"}"#,
        );
        Project(dir)
    }

    fn put(&self, rel: &str, text: &str) {
        common::put(&self.0.path(), rel, text);
    }

    fn read(&self, rel: &str) -> String {
        common::read(&self.0.path(), rel)
    }

    fn exists(&self, rel: &str) -> bool {
        Path::new(&self.0.join(rel)).exists()
    }

    /// The `.asmdef` names in a folder.
    fn asmdefs(&self, rel: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.0.join(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|f| f.ends_with(".asmdef"))
            .collect();
        names.sort();
        names
    }

    fn module(&self, input: &str) -> ToolExecutionResult {
        common::execute(ModuleCreateTool, input, common::context(&self.0.path())).unwrap()
    }

    /// `strada_create_module`, which must not refuse.
    fn created(&self, input: &str) -> (ToolExecutionResult, String) {
        let result = self.module(input);
        let content = common::content(&result);
        assert_ne!(result.is_error, Some(true), "refused: {content}");
        (result, content)
    }
}

fn files(result: &ToolExecutionResult, key: &str) -> Vec<String> {
    result
        .metadata
        .as_ref()
        .unwrap()
        .extra
        .get(key)
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "missing {part:?} in:\n{text}");
}

fn lacks(text: &str, part: &str) {
    assert!(!text.contains(part), "unexpected {part:?} in:\n{text}");
}

const QUARRY: &str = r#"{"name":"Quarry"}"#;

#[test]
fn keeps_the_implemented_files_and_creates_only_what_is_missing() {
    let p = Project::new();
    let system = format!("{MODULE}/Scripts/Systems/QuarrySystem.cs");
    let service = format!("{MODULE}/Scripts/Services/QuarryService.cs");
    p.put(&system, "class QuarrySystem { void Dig() {} }");
    p.put(&service, "class QuarryService { int Tonnage; }");

    let (result, content) = p.created(r#"{"name":"QuarryModule","include_system":true}"#);

    has(&p.read(&system), "Dig()");
    has(&p.read(&service), "int Tonnage;");
    assert!(p.exists(&format!("{MODULE}/Quarry.asmdef")));
    has(
        &p.read(&format!("{MODULE}/Scripts/QuarryModuleConfig.cs")),
        "class QuarryModuleConfig",
    );
    lacks(&content, "created successfully");
    has(&content.to_lowercase(), "kept");
    has(&content, &system);
    let kept = files(&result, "keptFiles");
    assert!(kept.contains(&system), "{kept:?}");
    assert!(kept.contains(&service), "{kept:?}");
    assert!(!files(&result, "createdFiles").contains(&system));
}

#[test]
fn creates_neither_half_of_the_service_pair_when_the_service_is_there() {
    let p = Project::new();
    let service = format!("{MODULE}/Scripts/Services/QuarryService.cs");
    p.put(&service, "class QuarryService { int Tonnage; }");

    let (result, content) = p.created(QUARRY);

    assert!(!p.exists(&format!("{MODULE}/Scripts/Services/IQuarryService.cs")));
    assert_eq!(p.read(&service), "class QuarryService { int Tonnage; }");
    lacks(
        &p.read(&format!("{MODULE}/Scripts/QuarryModuleConfig.cs")),
        "RegisterService",
    );
    has(&content, "RegisterService<IQuarryService, QuarryService>");
    has(&content, "not registered");
    let created = files(&result, "createdFiles");
    assert!(
        !created.iter().any(|f| f.ends_with("Service.cs")),
        "{created:?}"
    );
}

#[test]
fn finds_the_interface_where_the_frameworks_own_layout_files_it() {
    let p = Project::new();
    let interface = format!("{MODULE}/Scripts/Interfaces/IQuarryService.cs");
    p.put(
        &interface,
        "namespace Game.Modules.Quarry { public interface IQuarryService { void Reset(); } }",
    );

    let (_, content) = p.created(QUARRY);

    assert!(!p.exists(&format!("{MODULE}/Scripts/Services/IQuarryService.cs")));
    assert!(!p.exists(&format!("{MODULE}/Scripts/Services/QuarryService.cs")));
    lacks(
        &p.read(&format!("{MODULE}/Scripts/QuarryModuleConfig.cs")),
        "RegisterService",
    );
    has(&content, &interface);
}

#[test]
fn does_not_generate_a_system_declared_under_another_file_name() {
    let p = Project::new();
    let systems = format!("{MODULE}/Scripts/Systems/Pits/Systems.cs");
    p.put(
        &systems,
        "namespace Game.Modules.Quarry { public sealed class QuarrySystem : SystemBase { } }",
    );

    let (_, content) = p.created(r#"{"name":"Quarry","include_system":true}"#);

    assert!(!p.exists(&format!("{MODULE}/Scripts/Systems/QuarrySystem.cs")));
    has(&content, &systems);
}

#[test]
fn still_creates_and_registers_the_whole_pair_in_a_fresh_module() {
    let p = Project::new();
    p.created(QUARRY);
    has(
        &p.read(&format!("{MODULE}/Scripts/Services/IQuarryService.cs")),
        "interface IQuarryService",
    );
    has(
        &p.read(&format!("{MODULE}/Scripts/Services/QuarryService.cs")),
        "class QuarryService",
    );
    has(
        &p.read(&format!("{MODULE}/Scripts/QuarryModuleConfig.cs")),
        "RegisterService<IQuarryService, QuarryService>",
    );
}

#[test]
fn points_the_test_assemblies_at_the_module_assembly_it_kept() {
    let p = Project::new();
    p.put(
        &format!("{MODULE}/Hollowmere.Quarry.asmdef"),
        r#"{"name":"Hollowmere.Quarry"}"#,
    );

    p.created(QUARRY);

    assert_eq!(
        p.asmdefs(&format!("{MODULE}/Tests/Runtime")),
        ["Hollowmere.Quarry.Tests.asmdef"]
    );
    let asmdef = json::parse(&p.read(&format!(
        "{MODULE}/Tests/Runtime/Hollowmere.Quarry.Tests.asmdef"
    )))
    .unwrap();
    assert_eq!(
        asmdef.get("name"),
        Some(&Value::from("Hollowmere.Quarry.Tests"))
    );
    let references = asmdef.get("references").and_then(Value::as_array).unwrap();
    assert!(references.contains(&Value::from("Hollowmere.Quarry")));
    assert!(!references.contains(&Value::from("Game.Modules.Quarry")));
}

#[test]
fn keeps_a_test_assembly_the_tests_folder_has_above_the_mode_folder() {
    let p = Project::new();
    let kept = format!("{MODULE}/Tests/Game.Modules.Quarry.Tests.asmdef");
    p.put(&kept, r#"{"name":"Game.Modules.Quarry.Tests"}"#);

    let (_, content) = p.created(QUARRY);

    assert!(!p.exists(&format!(
        "{MODULE}/Tests/Runtime/Game.Modules.Quarry.Tests.asmdef"
    )));
    has(&content, &kept);
}

#[test]
fn keeps_a_hand_written_module_config_wherever_it_sits() {
    let p = Project::new();
    let config = format!("{MODULE}/QuarryModuleConfig.cs");
    p.put(&config, "class QuarryModuleConfig { /* mine */ }");

    let (_, content) = p.created(QUARRY);

    assert!(!p.exists(&format!("{MODULE}/Scripts/QuarryModuleConfig.cs")));
    has(&p.read(&config), "/* mine */");
    has(&content, &config);
}

#[test]
fn keeps_an_assembly_the_module_root_has_under_another_name() {
    let p = Project::new();
    p.put(
        &format!("{MODULE}/Game.Modules.Quarry.asmdef"),
        r#"{ "name": "Game.Modules.Quarry" }"#,
    );

    let (_, content) = p.created(QUARRY);

    assert_eq!(p.asmdefs(MODULE), ["Game.Modules.Quarry.asmdef"]);
    has(&content, &format!("{MODULE}/Game.Modules.Quarry.asmdef"));
}

#[test]
fn overwrites_nothing_when_the_whole_module_is_there() {
    let p = Project::new();
    p.created(QUARRY);
    let config = format!("{MODULE}/Scripts/QuarryModuleConfig.cs");
    p.put(&config, "// edited by hand");

    let (again, content) = p.created(QUARRY);

    assert_eq!(p.read(&config), "// edited by hand");
    assert!(files(&again, "createdFiles").is_empty());
    lacks(&content, "created successfully");
}

// ---- the single-file generators on a path that exists ----------------------------------------

const EXISTING: &str = "// real code — do not replace";

#[derive(Clone, Copy)]
enum Single {
    System,
    Component,
    Mediator,
}

impl Single {
    fn run(self, project: &Project, path: &str) -> ToolExecutionResult {
        let context = common::context(&project.0.path());
        let namespace = "Game.Modules.Quarry";
        match self {
            Single::System => common::execute(
                SystemCreateTool,
                &format!(
                    r#"{{"name":"QuarrySystem","path":"{path}","namespace":"{namespace}","query_components":["Chisel"]}}"#
                ),
                context,
            ),
            Single::Component => common::execute(
                ComponentCreateTool,
                &format!(
                    r#"{{"name":"Chisel","path":"{path}","namespace":"{namespace}","fields":[{{"name":"X","type":"int"}}]}}"#
                ),
                context,
            ),
            Single::Mediator => common::execute(
                MediatorCreateTool,
                &format!(
                    r#"{{"name":"ChiselMediator","view_type":"ChiselView","path":"{path}","namespace":"{namespace}"}}"#
                ),
                context,
            ),
        }
        .unwrap()
    }
}

fn leaves_the_file_as_it_was(tool: Single) {
    let p = Project::new();
    let path = format!("{MODULE}/Scripts/Systems/Existing.cs");
    p.put(&path, EXISTING);

    let result = tool.run(&p, &path);

    assert_eq!(p.read(&path), EXISTING);
    assert_eq!(result.is_error, Some(true));
    lacks(&common::content(&result), "created at");
    has(&common::content(&result), "already exists");
}

fn still_creates_a_file_that_is_not_there(tool: Single) {
    let p = Project::new();
    let path = format!("{MODULE}/Scripts/Systems/Fresh.cs");
    std::fs::create_dir_all(p.0.join(&format!("{MODULE}/Scripts/Systems"))).unwrap();

    let result = tool.run(&p, &path);

    let content = common::content(&result);
    assert_ne!(result.is_error, Some(true), "refused: {content}");
    has(&content, "created at");
    has(&p.read(&path), "namespace Game.Modules.Quarry");
}

#[test]
fn create_system_leaves_the_file_as_it_was() {
    leaves_the_file_as_it_was(Single::System);
}

#[test]
fn create_system_still_creates_a_file_that_is_not_there() {
    still_creates_a_file_that_is_not_there(Single::System);
}

#[test]
fn create_component_leaves_the_file_as_it_was() {
    leaves_the_file_as_it_was(Single::Component);
}

#[test]
fn create_component_still_creates_a_file_that_is_not_there() {
    still_creates_a_file_that_is_not_there(Single::Component);
}

#[test]
fn create_mediator_leaves_the_file_as_it_was() {
    leaves_the_file_as_it_was(Single::Mediator);
}

#[test]
fn create_mediator_still_creates_a_file_that_is_not_there() {
    still_creates_a_file_that_is_not_there(Single::Mediator);
}
