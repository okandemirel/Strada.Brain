//! `module-create-core-templates.test.ts`: a generated module is the one Core's generator makes.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::path::Path;

use common::{content, context, core, execute, put, tree};
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::Regex;
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;
use sb_unity::agents::tools::strada::module_templates::parse_module_source_templates;

/// Every install of `core-declaration-fixture.ts` also writes the `package.json` a real checkout
/// carries; `common::core` does not.
fn manifest(project: &str) {
    common::put(
        project,
        &format!("{}/package.json", core::ROOT),
        r#"{"name":"com.strada.core"}"#,
    );
}

/// `installCoreLayout`.
fn install_layout(project: &str, with_layout: bool, with_templates: bool) {
    core::install_layout(project, with_layout, with_templates);
    manifest(project);
}

/// `installCoreTemplates`.
fn install_templates(project: &str, source: &str) {
    core::install_templates(project, source);
    manifest(project);
}

const MODULE: &str = "Assets/Modules/HarborModule";

fn project(with_templates: bool) -> TempDir {
    let root = TempDir::new().unwrap();
    install_layout(&root.path(), true, with_templates);
    root
}

/// `{ name: "Harbor", ...flags }`.
fn run(root: &TempDir, flags: &[&str]) -> ToolExecutionResult {
    let flags: String = flags.iter().map(|f| format!(r#","{f}":true"#)).collect();
    execute(
        ModuleCreateTool,
        &format!(r#"{{"name":"Harbor"{flags}}}"#),
        context(&root.path()),
    )
    .unwrap()
}

fn assert_made(result: &ToolExecutionResult) {
    assert!(
        result.is_error != Some(true),
        "refused: {}",
        content(result)
    );
}

fn read(root: &TempDir, rel: &str) -> String {
    common::read(&root.path(), &format!("{MODULE}/{rel}"))
}

fn exists(root: &TempDir, rel: &str) -> bool {
    Path::new(&root.join(rel)).exists()
}

fn cs_files(root: &TempDir) -> Vec<String> {
    let mut out: Vec<String> = tree(&root.join(MODULE))
        .into_iter()
        .filter(|(rel, body)| body.is_some() && rel.ends_with(".cs"))
        .map(|(rel, _)| rel)
        .collect();
    out.sort();
    out
}

fn put_module(root: &TempDir, rel: &str, text: &str) {
    put(&root.path(), &format!("{MODULE}/{rel}"), text);
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern, "").unwrap().test(text).unwrap()
}

/// What Core's `Files()` renders for this selection, by file name.
fn core_files(selection: &[&str]) -> HashMap<String, String> {
    let selection: Vec<(&str, bool)> = selection.iter().map(|o| (*o, true)).collect();
    let templates = parse_module_source_templates(core::TEMPLATES_SOURCE, "fixture")
        .ok()
        .unwrap();
    templates
        .render("Harbor", "Game.Modules.Harbor", &selection)
        .unwrap()
        .into_iter()
        .map(|f| (f.file_name.to_string_lossy(), f.source.to_string_lossy()))
        .collect()
}

fn assert_cores_bytes(root: &TempDir, expected: &HashMap<String, String>) {
    for file in cs_files(root) {
        let name = file.rsplit('/').next().unwrap();
        assert_eq!(Some(&read(root, &file)), expected.get(name), "{file}");
    }
}

/// `source.replace(from, to)`: the first occurrence only.
fn edited(from: &str, to: &str) -> String {
    let out = core::TEMPLATES_SOURCE.replacen(from, to, 1);
    assert_ne!(out, core::TEMPLATES_SOURCE);
    out
}

#[test]
fn a_default_module_config_wired_an_iservice_interface_and_no_empty_system() {
    let root = project(true);
    let result = run(&root, &[]);
    assert_made(&result);

    assert_eq!(
        cs_files(&root),
        [
            "Scripts/HarborModuleConfig.cs",
            "Scripts/Interfaces/IHarborService.cs",
            "Scripts/Services/HarborService.cs",
        ]
    );

    let config = read(&root, "Scripts/HarborModuleConfig.cs");
    assert!(config.contains("builder.RegisterService<IHarborService, HarborService>();"));
    assert!(config.contains("var patterns = services.Get<PatternManager>();"));
    assert!(config.contains("patterns.RegisterService(services.Get<IHarborService>());"));
    assert!(
        read(&root, "Scripts/Interfaces/IHarborService.cs")
            .contains("public interface IHarborService : IService")
    );

    let expected = core_files(&["ModuleConfig", "ServiceInterface", "Service"]);
    assert_cores_bytes(&root, &expected);
    assert!(content(&result).contains("ModuleSourceTemplates.cs"));
}

#[test]
fn a_controller_and_config_data_come_from_cores_templates_too() {
    let root = project(true);
    let result = run(&root, &["include_controller", "include_data"]);
    assert_made(&result);

    assert_eq!(
        cs_files(&root),
        [
            "Scripts/Controllers/HarborController.cs",
            "Scripts/Data/UnityObjects/CD_Harbor.cs",
            "Scripts/Data/ValueObjects/HarborConfig.cs",
            "Scripts/HarborModuleConfig.cs",
            "Scripts/Interfaces/IHarborService.cs",
            "Scripts/Services/HarborService.cs",
        ]
    );
    let config = read(&root, "Scripts/HarborModuleConfig.cs");
    assert!(config.contains("builder.RegisterController<HarborController>();"));
    assert!(config.contains("patterns.RegisterController(services.Get<HarborController>());"));
    assert!(
        read(&root, "Scripts/Controllers/HarborController.cs")
            .contains("public class HarborController : TickableController")
    );
    assert!(
        read(&root, "Scripts/Data/UnityObjects/CD_Harbor.cs")
            .contains("public class CD_Harbor : ConfigData<HarborConfig>")
    );

    let expected = core_files(&[
        "ModuleConfig",
        "ServiceInterface",
        "Service",
        "Controller",
        "ConfigData",
        "ValueObject",
    ]);
    assert_cores_bytes(&root, &expected);
}

#[test]
fn a_system_only_when_asked_for_and_then_cores() {
    let root = project(true);
    run(&root, &[]);
    assert!(!exists(
        &root,
        &format!("{MODULE}/Scripts/Systems/HarborSystem.cs")
    ));

    let asked = project(true);
    let result = run(&asked, &["include_system"]);
    assert_made(&result);
    let system = read(&asked, "Scripts/Systems/HarborSystem.cs");
    assert_eq!(
        Some(&system),
        core_files(&["EcsSystem"]).get("HarborSystem.cs")
    );
    assert!(!matches(r"TODO|\/\/\s*ForEach", &system));
}

#[test]
fn registers_only_what_this_call_made() {
    let root = project(true);
    put_module(
        &root,
        "Scripts/Services/HarborService.cs",
        "namespace Game.Modules.Harbor { public class HarborService { public int Berths; } }",
    );

    let result = run(&root, &["include_controller"]);
    assert_made(&result);
    assert!(read(&root, "Scripts/Services/HarborService.cs").contains("Berths"));
    assert!(!exists(
        &root,
        &format!("{MODULE}/Scripts/Interfaces/IHarborService.cs")
    ));

    let config = read(&root, "Scripts/HarborModuleConfig.cs");
    assert!(!config.contains("RegisterService"));
    assert!(config.contains("patterns.RegisterController(services.Get<HarborController>());"));
    assert!(!read(&root, "Scripts/Controllers/HarborController.cs").contains("[Inject]"));
}

#[test]
fn a_hand_written_controller_is_kept_and_reported_unregistered() {
    let root = project(true);
    put_module(
        &root,
        "Scripts/Controllers/HarborController.cs",
        "namespace Game.Modules.Harbor { public class HarborController { public int Tugs; } }",
    );

    let result = run(&root, &["include_controller"]);
    assert_made(&result);
    assert!(read(&root, "Scripts/Controllers/HarborController.cs").contains("Tugs"));
    assert!(!read(&root, "Scripts/HarborModuleConfig.cs").contains("RegisterController"));

    let text = content(&result);
    assert!(text.contains("Scripts/Controllers/HarborController.cs"));
    assert!(matches("not register", &text));
    assert!(text.contains("builder.RegisterController<HarborController>()"));
    assert!(text.contains("patterns.RegisterController(services.Get<HarborController>())"));

    // A file on the controller's path that declares nothing yet is kept too.
    let placeholder = project(true);
    put_module(
        &placeholder,
        "Scripts/Controllers/HarborController.cs",
        "// to do",
    );
    let kept = run(&placeholder, &["include_controller"]);
    assert_made(&kept);
    assert!(!read(&placeholder, "Scripts/HarborModuleConfig.cs").contains("RegisterController"));
    assert!(content(&kept).contains("builder.RegisterController<HarborController>()"));
}

#[test]
fn a_kept_config_is_named_with_what_is_left_to_register() {
    let root = project(true);
    put_module(&root, "Scripts/HarborModuleConfig.cs", "// mine");

    let result = run(&root, &[]);
    assert_made(&result);
    assert_eq!(read(&root, "Scripts/HarborModuleConfig.cs"), "// mine");
    assert!(matches(
        "RegisterService<IHarborService, HarborService>",
        &content(&result)
    ));
    assert!(matches("PatternManager", &content(&result)));
}

#[test]
fn a_core_without_templates_keeps_brains_own_says_so_and_makes_no_system() {
    let root = project(false);
    let result = run(&root, &[]);
    assert_made(&result);
    assert!(
        read(&root, "Scripts/HarborModuleConfig.cs")
            .contains("class HarborModuleConfig : ModuleConfig")
    );
    assert!(!exists(
        &root,
        &format!("{MODULE}/Scripts/Systems/HarborSystem.cs")
    ));
    assert!(matches("declares no module templates", &content(&result)));
}

#[test]
fn without_core_templates_a_system_asked_for_is_cores_shape() {
    let root = project(false);
    let result = run(&root, &["include_system"]);
    assert_made(&result);
    let system = read(&root, "Scripts/Systems/HarborSystem.cs");
    assert!(system.contains("public class HarborSystem : SystemBase"));
    assert!(system.contains("protected override void OnUpdate(float deltaTime)"));
    assert!(!matches(r"TODO|\/\/\s*ForEach", &system));
}

#[test]
fn unreadable_templates_refuse_name_the_construct_and_write_nothing() {
    let root = project(false);
    install_templates(
        &root.path(),
        &edited(
            "var files = new List<GeneratedFile>(16);",
            "var files = new List<GeneratedFile>(16);\n            switch (name) { default: break; }",
        ),
    );

    let result = run(&root, &[]);
    assert_eq!(result.is_error, Some(true));
    assert!(content(&result).contains("ModuleSourceTemplates.cs"));
    assert!(matches("switch", &content(&result)));
    assert!(!exists(&root, "Assets"));
}

#[test]
fn refuses_a_framework_member_it_would_otherwise_print() {
    let root = project(false);
    install_templates(
        &root.path(),
        &edited(
            r#"sb.AppendLine($"    public interface I{name}Service : IService");"#,
            r#"sb.AppendLine(string.Empty); sb.AppendLine($"    public interface I{name}Service : IService");"#,
        ),
    );

    let result = run(&root, &[]);
    assert_eq!(result.is_error, Some(true));
    let text = content(&result);
    assert!(text.contains("ModuleSourceTemplates.cs"));
    assert!(matches(r"string\.Empty", &text));
    assert!(matches(
        r"by hand from Packages\/Submodules\/Strada\.Core\/.*ModuleSourceTemplates\.cs",
        &text
    ));
    assert!(!exists(&root, "Assets"));
}

#[test]
fn refuses_a_requested_component_whose_option_core_does_not_declare() {
    let root = project(false);
    let renamed = core::TEMPLATES_SOURCE.replace("EcsSystem", "EntitySystem");
    install_templates(&root.path(), &renamed);

    let asked = run(&root, &["include_system"]);
    assert_eq!(asked.is_error, Some(true));
    assert!(matches("EcsSystem", &content(&asked)));
    assert!(content(&asked).contains("ModuleSourceTemplates.cs"));
    assert!(!exists(&root, "Assets"));

    // Not asking for it asks nothing of the missing option.
    let plain = run(&root, &[]);
    assert_made(&plain);
}
