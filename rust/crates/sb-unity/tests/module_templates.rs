//! `module-templates.test.ts`. The case that compiles Core's templates with `dotnet` has no
//! counterpart here: these tests run no external program.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::core;
use sb_js::{Regex, path};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::module_folders::NodeFs;
use sb_unity::agents::tools::strada::module_templates::{
    ModuleSourceTemplates, TEMPLATE_DECLARATION_FILE, TemplateLookup,
    parse_module_source_templates, read_templates_at,
};

/// Every install of `core-declaration-fixture.ts` also writes the `package.json` a real checkout
/// carries; `common::core` does not.
fn manifest(project: &str) {
    common::put(
        project,
        &format!("{}/package.json", core::ROOT),
        r#"{"name":"com.strada.core"}"#,
    );
}

/// `installCoreTemplates`.
fn install_templates(project: &str, source: &str) {
    core::install_templates(project, source);
    manifest(project);
}

const OPTION_FIELDS: [&str; 16] = [
    "ModuleConfig",
    "ServiceInterface",
    "Service",
    "Controller",
    "Model",
    "View",
    "EcsSystem",
    "EcsComponent",
    "EntityMediator",
    "ConfigData",
    "ValueObject",
    "Events",
    "Signals",
    "RuntimeTests",
    "EditorTests",
    "Summaries",
];

fn fixture() -> ModuleSourceTemplates {
    parse_module_source_templates(core::TEMPLATES_SOURCE, "fixture")
        .ok()
        .unwrap()
}

/// Option bit i is `OPTION_FIELDS[i]`, the constructor's parameter order.
fn selection_of(mask: u32) -> Vec<(&'static str, bool)> {
    OPTION_FIELDS
        .iter()
        .enumerate()
        .map(|(bit, f)| (*f, (mask & (1 << bit)) != 0))
        .collect()
}

/// `(component, fileName, source)` of each file of `Harbor`.
fn render(
    templates: &ModuleSourceTemplates,
    selection: &[(&str, bool)],
) -> Vec<(String, String, String)> {
    templates
        .render("Harbor", "Game.Modules.Harbor", selection)
        .unwrap()
        .into_iter()
        .map(|f| {
            (
                f.component,
                f.file_name.to_string_lossy(),
                f.source.to_string_lossy(),
            )
        })
        .collect()
}

fn unreadable(source: &str) -> String {
    let root = TempDir::new().unwrap();
    install_templates(&root.path(), source);
    match read_templates_at(&root.join(core::ROOT), &NodeFs) {
        TemplateLookup::Unreadable(reason) => reason.to_string_lossy(),
        TemplateLookup::Declared(_) => panic!("declared, not unreadable"),
        TemplateLookup::Absent => panic!("absent, not unreadable"),
    }
}

/// `source.replace(from, to)`, the first occurrence, which must be there.
fn replaced(source: &str, from: &str, to: &str) -> String {
    let out = source.replacen(from, to, 1);
    assert_ne!(out, source, "nothing to replace: {from}");
    out
}

fn edited(from: &str, to: &str) -> String {
    replaced(core::TEMPLATES_SOURCE, from, to)
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern, "").unwrap().test(text).unwrap()
}

// reading ModuleSourceTemplates.cs

#[test]
fn reads_the_option_fields_off_the_constructor() {
    assert_eq!(fixture().options, OPTION_FIELDS);
}

#[test]
fn runs_files_in_cores_order_with_cores_text() {
    let files = render(
        &fixture(),
        &[
            ("ModuleConfig", true),
            ("ServiceInterface", true),
            ("Service", true),
            ("ConfigData", true),
            ("ValueObject", true),
        ],
    );
    let listed: Vec<(&str, &str)> = files
        .iter()
        .map(|(component, name, _)| (component.as_str(), name.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("ModuleConfig", "HarborModuleConfig.cs"),
            ("ServiceInterface", "IHarborService.cs"),
            ("Service", "HarborService.cs"),
            ("ConfigData", "CD_Harbor.cs"),
            ("ValueObject", "HarborConfig.cs"),
        ]
    );
    assert_eq!(
        files[0].2,
        [
            "using UnityEngine;",
            "using Strada.Core.DI;",
            "using Strada.Core.Modules;",
            "using Strada.Core.Patterns;",
            "",
            "namespace Game.Modules.Harbor",
            "{",
            "    /// <summary>",
            "    /// Module configuration for Harbor.",
            "    /// </summary>",
            r#"    [CreateAssetMenu(fileName = "HarborModuleConfig", menuName = "Harbor/Module Config")]"#,
            "    public class HarborModuleConfig : ModuleConfig",
            "    {",
            "        protected override void Configure(IModuleBuilder builder)",
            "        {",
            "            builder.RegisterService<IHarborService, HarborService>();",
            "        }",
            "",
            "        /// <summary>",
            "        /// Hands the module's controllers and services to the bootstrapper's PatternManager,",
            "        /// which initializes them after every module is installed, ticks them each frame and",
            "        /// disposes them at shutdown.",
            "        /// </summary>",
            "        public override void Initialize(IServiceLocator services)",
            "        {",
            "            var patterns = services.Get<PatternManager>();",
            "            patterns.RegisterService(services.Get<IHarborService>());",
            "        }",
            "",
            "        public override void Shutdown()",
            "        {",
            "        }",
            "    }",
            "}",
            "",
        ]
        .join("\n")
    );
}

#[test]
fn takes_an_unset_option_at_cores_default() {
    let config = render(&fixture(), &[("ModuleConfig", true)]).remove(0).2;
    assert!(config.contains("/// Module configuration for Harbor."));
    assert!(!config.contains("RegisterService"));
    assert!(!config.contains("PatternManager>()"));
    let plain = render(&fixture(), &[("ModuleConfig", true), ("Summaries", false)])
        .remove(0)
        .2;
    assert!(!plain.contains("/// Module configuration"));
}

#[test]
fn calls_a_core_without_the_file_absent_not_unreadable() {
    let root = TempDir::new().unwrap();
    assert!(matches!(
        read_templates_at(&root.path(), &NodeFs),
        TemplateLookup::Absent
    ));
}

// a template file this reader cannot follow is unreadable, with the reason

#[test]
fn a_construct_outside_the_part_of_csharp_it_reads() {
    let reason = unreadable(&edited(
        "var files = new List<GeneratedFile>(16);",
        "var files = new List<GeneratedFile>(16);\n switch (name) { }",
    ));
    assert!(reason.contains(TEMPLATE_DECLARATION_FILE));
    assert!(matches("switch", &reason));
}

#[test]
fn a_call_on_a_value_it_does_not_model_found_when_the_file_is_read() {
    let reason = unreadable(&edited(
        r#"sb.AppendLine($"    public class {name}Controller : TickableController");"#,
        r#"sb.AppendLine($"    public class {name}Controller : TickableController"); sb.Clear();"#,
    ));
    assert!(matches("Clear", &reason));
}

#[test]
fn no_files_at_all() {
    let reason = unreadable(&edited("Files(string name", "AllFiles(string name"));
    assert!(matches("Files", &reason));
}

fn with_service_line(replacement: &str) -> String {
    edited(
        r#"sb.AppendLine($"    public interface I{name}Service : IService");"#,
        replacement,
    )
}

#[test]
fn a_class_level_constant_it_does_not_read() {
    let source = replaced(
        &with_service_line(
            r#"sb.AppendLine($"{Indent}public interface I{name}Service : IService");"#,
        ),
        "public static class ModuleSourceTemplates\n    {",
        "public static class ModuleSourceTemplates\n    {\n        private const string Indent = \"    \";",
    );
    assert!(matches("Indent", &unreadable(&source)));
}

#[test]
fn a_framework_member_it_does_not_model_string_empty() {
    let source = with_service_line(
        r#"sb.AppendLine(string.Empty); sb.AppendLine($"    public interface I{name}Service : IService");"#,
    );
    assert!(matches(r"string\.Empty", &unreadable(&source)));
}

#[test]
fn a_framework_type_it_does_not_model_environment_new_line() {
    let source = with_service_line(
        r#"sb.Append($"    public interface I{name}Service : IService{Environment.NewLine}");"#,
    );
    assert!(matches("Environment", &unreadable(&source)));
}

#[test]
fn a_comparison_of_values_it_does_not_model() {
    let source = edited(
        "if (enabled) files.Add(new GeneratedFile(component, fileName, source()));",
        "if (enabled && component != Config.ComponentType.Events) files.Add(new GeneratedFile(component, fileName, source()));",
    );
    assert!(matches("ComponentType", &unreadable(&source)));
}

#[test]
fn a_list_built_from_another() {
    let source = edited(
        "foreach (var u in usings)",
        "foreach (var u in new List<string>(usings))",
    );
    assert!(matches("List<string>", &unreadable(&source)));
}

// a selection names only options Core declares

#[test]
fn refuses_a_field_module_template_options_does_not_have() {
    let message = match fixture().render(
        "Harbor",
        "Game.Modules.Harbor",
        &[("ModuleConfig", true), ("Systems", true)],
    ) {
        Ok(_) => panic!("rendered without the option"),
        Err(message) => message.to_string_lossy(),
    };
    assert!(matches("Systems", &message), "{message}");
}

#[test]
fn a_file_that_would_never_finish() {
    let looping = edited(
        "foreach (var u in usings)\n                sb.AppendLine(u);",
        "var grow = new List<string> { \"x\" };\n            foreach (var g in grow) grow.Add(g);",
    );
    assert!(matches("runs longer", &unreadable(&looping)));

    let recursing = edited(
        "var sb = new StringBuilder();",
        "var sb = new StringBuilder(); Wrap(ns, usings, writeBody);",
    );
    assert!(matches("nest deeper", &unreadable(&recursing)));
}

// the real Strada.Core templates

fn core_path_from_env() -> Option<String> {
    std::env::var("STRADA_CORE_PATH")
        .ok()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
}

/// The checkout `STRADA_CORE_PATH` names, or the one beside the repository.
fn core_root() -> String {
    core_path_from_env()
        .unwrap_or_else(|| path::join(&[env!("CARGO_MANIFEST_DIR"), "../../../../Strada.Core"]))
}

/// `None` where the checkout has no templates.
fn real_lookup() -> Option<TemplateLookup> {
    let root = core_root();
    Path::new(&path::join(&[&root, TEMPLATE_DECLARATION_FILE]))
        .exists()
        .then(|| read_templates_at(&root, &NodeFs))
}

fn declared(lookup: TemplateLookup) -> ModuleSourceTemplates {
    match lookup {
        TemplateLookup::Declared(templates) => templates,
        TemplateLookup::Unreadable(reason) => panic!("unreadable: {}", reason.to_string_lossy()),
        TemplateLookup::Absent => panic!("absent"),
    }
}

#[test]
fn finds_a_strada_core_checkout_where_strada_core_path_points() {
    if core_path_from_env().is_none() {
        return;
    }
    let root = core_root();
    let name = std::fs::read_to_string(path::join(&[&root, "package.json"]))
        .ok()
        .map(|manifest| sb_js::json::parse(&manifest).unwrap())
        .and_then(|manifest| manifest.get("name").cloned());
    assert_eq!(
        name,
        Some(sb_js::json::Value::from("com.strada.core")),
        "{root} is not a Strada.Core checkout"
    );
}

#[test]
fn are_read() {
    let Some(lookup) = real_lookup() else {
        return;
    };
    declared(lookup);
}

#[test]
fn agree_with_the_fixture_copy() {
    let Some(lookup) = real_lookup() else {
        return;
    };
    let templates = declared(lookup);
    let fixture = fixture();
    let bits = 0..u32::try_from(OPTION_FIELDS.iter().count()).unwrap();
    let mut masks: Vec<u32> = vec![0, 0xffff];
    masks.extend(bits.clone().map(|bit| 1 << bit));
    masks.extend(bits.map(|bit| 0xffff & !(1 << bit)));
    let mut m: u32 = 0x1357;
    while masks.len() < 200 {
        masks.push(m);
        m = (m * 7919 + 104_729) % 0x10000;
    }
    for mask in masks {
        assert_eq!(
            render(&templates, &selection_of(mask)),
            render(&fixture, &selection_of(mask)),
            "selection {mask}"
        );
    }
}
