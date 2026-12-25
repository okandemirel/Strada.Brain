//! Ports of `concrete-classes.test.ts`, `framework-prompt-generator.test.ts` and
//! `generator-preference.test.ts` of `intelligence/framework/`.

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::rc::Rc;

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::json::Value;
use sb_js::jsre::RegExp;

fn matches(text: &str, pattern: &str, flags: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    RegExp::from_str(pattern, flags)
        .unwrap()
        .try_exec(&units)
        .unwrap()
        .is_some()
}

fn generator(store: &Rc<FrameworkKnowledgeStore>, max: Option<f64>) -> FrameworkPromptGenerator {
    FrameworkPromptGenerator::new(Rc::clone(store), max, None)
}

fn section(generator: &FrameworkPromptGenerator) -> Option<String> {
    generator
        .build_framework_knowledge_section()
        .unwrap()
        .map(|s| s.to_string_lossy())
}

// ─── The classes a plan can name ────────────────────────────────────────────

fn section_for(classes: Vec<ClassInfo>) -> String {
    let (store, _dir) = temp_store();
    store
        .store_snapshot(
            &FrameworkApiSnapshot {
                namespaces: list(&["Strada.Core.Sync"]),
                classes,
                file_count: 1.0,
                ..empty_snapshot()
            },
            None,
        )
        .unwrap();
    section(&generator(&store, None)).unwrap_or_default()
}

#[test]
fn renders_concrete_classes_not_only_the_abstract_ones() {
    run(async {
        let section = section_for(vec![
            class("SystemBase", "Strada.Core.ECS", &[], true),
            class("ViewSyncRunner", "Strada.Core.Sync", &[], false),
            class("StradaLog", "Strada.Core.Logging", &[], false),
        ]);

        assert!(section.contains("ViewSyncRunner"));
        assert!(section.contains("StradaLog"));
        assert!(section.contains("SystemBase"));
    });
}

#[test]
fn groups_them_by_namespace_so_the_shape_of_the_framework_survives() {
    run(async {
        let section = section_for(vec![
            class("EntityView", "Strada.Core.Sync", &[], false),
            class("ViewPool", "Strada.Core.Sync", &[], false),
        ]);

        assert!(matches(
            &section,
            r"`Strada\.Core\.Sync`: .*EntityView.*ViewPool",
            "u"
        ));
    });
}

#[test]
fn caps_a_huge_namespace_rather_than_burying_the_rest() {
    run(async {
        let many = (0..60)
            .map(|i| class(&format!("Type{i}"), "Strada.Core.Big", &[], false))
            .collect();

        assert!(section_for(many).contains("(+20 more)"));
    });
}

#[test]
fn says_nothing_when_a_package_has_no_concrete_classes() {
    run(async {
        let section = section_for(vec![class("SystemBase", "Strada.Core.ECS", &[], true)]);

        assert!(!section.contains("### Classes by namespace"));
    });
}

// ─── The char cap ───────────────────────────────────────────────────────────

fn many(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i}")).collect()
}

fn many_js(prefix: &str, n: usize) -> Vec<sb_js::JsString> {
    many(prefix, n).iter().map(|t| js(t)).collect()
}

fn big_snapshot() -> FrameworkApiSnapshot {
    let under = |prefix: &str, names: usize, suffix: &str, each: usize| -> NameMap {
        many(prefix, names)
            .iter()
            .map(|n| (js(n), many_js(&format!("{n}{suffix}"), each)))
            .collect()
    };
    FrameworkApiSnapshot {
        git_hash: Value::from("abc"),
        namespaces: many_js("Strada.Ns", 12),
        base_classes: under("Base", 10, "Derived", 40),
        attributes: under("Attr", 10, "Use", 20),
        interfaces: many("IService", 60)
            .iter()
            .map(|name| InterfaceInfo {
                name: js(name),
                namespace: js("Strada.Core"),
                methods: many_js("Method", 12),
            })
            .collect(),
        enums: many("Mode", 40)
            .iter()
            .map(|name| EnumInfo {
                name: js(name),
                namespace: js("Strada.Core"),
                values: many_js("V", 16),
            })
            .collect(),
        classes: many("Service", 80)
            .iter()
            .enumerate()
            .map(|(i, name)| {
                class(
                    name,
                    &format!("Strada.Ns{}", i % 40),
                    &["MonoBehaviour"],
                    false,
                )
            })
            .collect(),
        structs: many("Data", 40)
            .iter()
            .map(|name| StructInfo {
                name: js(name),
                namespace: js("Strada.Core"),
                base_types: Vec::new(),
            })
            .collect(),
        ..empty_snapshot()
    }
}

fn big_store() -> (Rc<FrameworkKnowledgeStore>, sb_replay::TempDir) {
    let (store, dir) = temp_store();
    store.store_snapshot(&big_snapshot(), None).unwrap();
    (store, dir)
}

#[test]
fn leaves_a_section_that_fits_untrimmed() {
    run(async {
        let (store, _dir) = big_store();
        let generator = generator(&store, Some(1_000_000.0));
        assert!(section(&generator).is_some());
        assert_eq!(generator.get_last_trim(), None);
    });
}

#[test]
fn halves_the_list_lengths_until_the_section_fits_keeps_every_subsection_and_reports_the_trim() {
    run(async {
        let (store, _dir) = big_store();
        let full = generator(&store, Some(1_000_000.0))
            .build_framework_knowledge_section()
            .unwrap()
            .unwrap();
        let cap = (full.len() / 3) as f64;
        let trimming = generator(&store, Some(cap));
        let trimmed = trimming
            .build_framework_knowledge_section()
            .unwrap()
            .unwrap();
        assert!(trimmed.len() < full.len());
        let trim = trimming.get_last_trim().unwrap();
        assert!(trim.density < 1.0);
        assert_eq!(trim.untrimmed_chars, full.len());
        assert_eq!(trim.chars, trimmed.len());
        // The same headings survive the trim.
        let headings = |text: &sb_js::JsString| {
            text.to_string_lossy()
                .split('\n')
                .filter(|l| l.starts_with('#'))
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(headings(&trimmed), headings(&full));
        // The trim is disclosed.
        assert!(matches(
            &trimmed.to_string_lossy(),
            r"\.\.\. and \d+ more namespaces",
            ""
        ));
        // Cached: a second call is the same trimmed section.
        assert_eq!(
            trimming.build_framework_knowledge_section().unwrap(),
            Some(trimmed)
        );
    });
}

#[test]
fn an_empty_store_yields_no_section_and_no_trim() {
    run(async {
        let (store, _dir) = temp_store();
        let generator = generator(&store, Some(5_000.0));
        assert_eq!(section(&generator), None);
        assert_eq!(generator.get_last_trim(), None);
    });
}

// ─── Generator preference ───────────────────────────────────────────────────

const GENERATORS: [(&str, &str); 3] = [
    ("strada_create_module", "Create a Strada module"),
    ("strada_create_component", "Create a component"),
    ("strada_scaffold_feature", "Scaffold a feature"),
];

/// The section of a store that holds only an MCP snapshot with these tools.
fn mcp_section(tools: Option<&[(&str, &str)]>, origin: &str) -> Option<String> {
    let (store, _dir) = temp_store();
    if let Some(tools) = tools {
        let snapshot = FrameworkApiSnapshot {
            package_id: "mcp".to_owned(),
            tools: tools
                .iter()
                .map(|(name, description)| ToolInfo {
                    name: js(name),
                    description: js(description),
                    input_schema_keys: list(&["moduleName"]),
                })
                .collect(),
            file_count: 10.0,
            source_origin: origin.to_owned(),
            ..empty_snapshot()
        };
        store.store_snapshot(&snapshot, None).unwrap();
    }
    section(&generator(&store, None))
}

#[test]
fn tells_the_agent_to_call_the_generators_instead_of_writing_files_by_hand() {
    run(async {
        let section = mcp_section(Some(&GENERATORS), "local").unwrap();
        assert!(section.contains("Creating Strada Code"));
        assert!(matches(
            &section,
            "rather than writing the files by hand",
            "i"
        ));
        assert!(section.contains("strada_create_module"));
        assert!(section.contains("strada_scaffold_feature"));
    });
}

#[test]
fn warns_about_the_argument_name_mismatch_that_a_batch_hides() {
    run(async {
        let section = mcp_section(Some(&GENERATORS), "local").unwrap();
        assert!(matches(&section, "exact parameter names", "i"));
    });
}

#[test]
fn advertises_only_generators_present_in_the_live_snapshot() {
    run(async {
        let section = mcp_section(Some(&GENERATORS[..1]), "local").unwrap();
        assert!(section.contains("strada_create_module"));
        assert!(!section.contains("strada_create_component"));
    });
}

#[test]
fn says_nothing_when_the_snapshot_has_no_generators() {
    run(async {
        let tools = [("unity_compile_status", "Compile status")];
        let section = mcp_section(Some(&tools), "local").unwrap_or_default();
        assert!(!section.contains("Creating Strada Code"));
    });
}

#[test]
fn says_nothing_when_the_framework_is_not_installed_at_all() {
    run(async {
        assert_eq!(mcp_section(None, "local"), None);
    });
}

#[test]
fn says_nothing_about_generators_when_the_snapshot_came_from_a_clone_not_this_project() {
    run(async {
        let tools = [("strada_create_module", "Create a module")];
        for origin in ["git-clone", "cached"] {
            let section = mcp_section(Some(&tools), origin).unwrap();
            assert!(!section.contains("This project has Strada installed"));
            assert!(!section.contains("## Creating Strada Code"));
            assert!(!section.contains("(live —"));
            assert!(section.contains("not installed here"));
        }
    });
}

#[test]
fn still_tells_the_agent_to_use_the_generators_for_an_installed_package_guard() {
    run(async {
        let tools = [("strada_create_module", "Create a module")];
        let section = mcp_section(Some(&tools), "local").unwrap();
        assert!(section.contains("This project has Strada installed"));
        assert!(section.contains("(live —"));
    });
}
