//! `module-create.test.ts`. The original mocks the path guard; here the real one judges the
//! same inputs.

#![allow(clippy::unwrap_used)]

mod common;

use common::core;
use common::{content, context, execute, read, tree};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;

/// Every install of `core-declaration-fixture.ts` also writes the `package.json` a real checkout
/// carries; `common::core` does not.
fn manifest(project: &str) {
    common::put(
        project,
        &format!("{}/package.json", core::ROOT),
        r#"{"name":"com.strada.core"}"#,
    );
}

/// `installCoreDeclaration`.
fn install_declaration(project: &str) {
    core::install_declaration(project);
    manifest(project);
}

const MODULE: &str = "Assets/Modules/CombatModule";

fn project() -> TempDir {
    let root = TempDir::new().unwrap();
    install_declaration(&root.path());
    root
}

fn run_in(input: &str, ctx: ToolContext) -> ToolExecutionResult {
    execute(ModuleCreateTool, input, ctx).unwrap()
}

fn run(root: &TempDir, input: &str) -> ToolExecutionResult {
    run_in(input, context(&root.path()))
}

fn written(root: &TempDir, rel: &str) -> String {
    read(&root.path(), &format!("{MODULE}/{rel}"))
}

fn entries(root: &TempDir, directories: bool) -> Vec<String> {
    let mut out: Vec<String> = tree(&root.join(MODULE))
        .into_iter()
        .filter(|(_, body)| body.is_none() == directories)
        .map(|(rel, _)| rel.trim_end_matches('/').to_owned())
        .collect();
    out.sort();
    out
}

fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => s.to_string_lossy(),
                other => panic!("not a string: {other:?}"),
            })
            .collect(),
        other => panic!("not an array: {other:?}"),
    }
}

#[test]
fn creates_full_module_with_system_and_service() {
    let root = project();
    let result = run(
        &root,
        r#"{"name":"Combat","include_system":true,"include_service":true}"#,
    );

    assert!(result.is_error.is_none(), "{}", content(&result));
    assert!(content(&result).contains("Module 'Combat' created"));

    assert_eq!(
        entries(&root, true),
        [
            "Art",
            "Art/Materials",
            "Art/Models",
            "Art/Prefabs",
            "Art/Textures",
            "Audio",
            "Prefabs",
            "Resources",
            "Scenes",
            "Scriptables",
            "Scripts",
            "Scripts/Components",
            "Scripts/Interfaces",
            "Scripts/Services",
            "Scripts/Systems",
            "Settings",
            "Sprites",
            "Tests",
            "Tests/Editor",
            "Tests/Runtime",
        ]
    );

    assert_eq!(entries(&root, false).len(), 7);
    let metadata = result.metadata.as_ref().unwrap();
    assert_eq!(strings(metadata.extra.get("createdFiles")).len(), 7);

    let asmdef = json::parse(&written(&root, "Combat.asmdef")).unwrap();
    assert_eq!(
        strings(asmdef.get("references")),
        [
            "Strada.Core",
            "Unity.Burst",
            "Unity.Collections",
            "Unity.Mathematics",
            "Unity.Entities",
        ]
    );

    let config = written(&root, "Scripts/CombatModuleConfig.cs");
    assert!(config.contains("class CombatModuleConfig : ModuleConfig"));
    assert!(config.contains("RegisterService<ICombatService, CombatService>"));
    assert!(config.contains("using Strada.Core.Modules;"));
    assert!(config.contains("using Strada.Core.DI;"));

    let system = written(&root, "Scripts/Systems/CombatSystem.cs");
    assert!(system.contains("using Strada.Core.ECS.Systems;"));
    assert!(system.contains("using Strada.Core.Modules;"));
    assert!(system.contains("[StradaSystem]"));
    assert!(system.contains("[ExecutionOrder(0)]"));
    assert!(system.contains("protected override void OnInitialize()"));
    assert!(system.contains("protected override void OnDispose()"));
    assert!(!system.contains("World.Query"));

    let service = written(&root, "Scripts/Services/CombatService.cs");
    assert!(service.contains("using Strada.Core.Patterns;"));
    assert!(service.contains("class CombatService : Service, ICombatService"));
}

#[test]
fn creates_module_without_system_and_service() {
    let root = project();
    let result = run(
        &root,
        r#"{"name":"Combat","include_system":false,"include_service":false}"#,
    );

    assert!(result.is_error.is_none(), "{}", content(&result));
    assert_eq!(entries(&root, false).len(), 4);
}

#[test]
fn returns_error_for_lowercase_module_name() {
    let root = project();
    let result = run(&root, r#"{"name":"combat"}"#);
    assert_eq!(result.is_error, Some(true));
    assert!(content(&result).contains("uppercase"));
}

#[test]
fn returns_error_for_invalid_module_name() {
    let root = project();
    let result = run(&root, r#"{"name":"123Bad"}"#);
    assert_eq!(result.is_error, Some(true));
}

#[test]
fn returns_error_for_invalid_namespace() {
    let root = project();
    let result = run(&root, r#"{"name":"Combat","namespace":"bad;ns"}"#);
    assert_eq!(result.is_error, Some(true));
    assert!(content(&result).contains("invalid namespace"));
}

#[test]
fn returns_error_in_read_only_mode() {
    let root = project();
    let ctx = ToolContext {
        read_only: true,
        ..context(&root.path())
    };
    let result = run_in(r#"{"name":"Combat"}"#, ctx);
    assert_eq!(result.is_error, Some(true));
}

#[test]
fn uses_default_path_and_namespace() {
    let root = project();
    run(&root, r#"{"name":"Combat"}"#);
    assert!(
        written(&root, "Scripts/CombatModuleConfig.cs").contains("namespace Game.Modules.Combat")
    );
}

#[test]
fn creates_correct_directory_structure() {
    let root = project();
    run(&root, r#"{"name":"Combat","include_system":true}"#);
    let dirs = entries(&root, true);
    let has = |d: &str| dirs.iter().any(|x| x == d);
    assert!(has("Scripts/Systems"));
    assert!(has("Scripts/Services"));
    assert!(has("Scripts/Components"));
    assert!(!dirs.iter().any(|d| d.ends_with("Mediators")));
    assert!(has("Scripts/Interfaces"));
}

#[test]
fn test_assemblies_name_a_kept_assembly_as_its_file_spells_it() {
    let root = project();
    common::put(
        &root.path(),
        &format!("{MODULE}/Own.asmdef"),
        r#"{"name":"Own\ud800"}"#,
    );
    let result = run(&root, r#"{"name":"Combat"}"#);
    assert_ne!(result.is_error, Some(true), "{}", content(&result));
    // On disk a lone surrogate in a file name is U+FFFD; in JSON text it stays an escape.
    let text = written(&root, "Tests/Runtime/Own\u{fffd}.Tests.asmdef");
    assert!(text.contains(r#""name": "Own\ud800.Tests""#), "{text}");
    assert!(text.contains(r#""Own\ud800","#), "{text}");
}
