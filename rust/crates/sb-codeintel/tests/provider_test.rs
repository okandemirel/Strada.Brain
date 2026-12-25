//! Port of the schema provider and prompt generator cases of
//! `intelligence/framework/framework-provider.test.ts`.

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::rc::Rc;

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_schema_provider::*;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;

const SYSTEMS: &str = "Strada.Core.ECS.Systems";

fn test_snapshot() -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        git_hash: Value::from("abc1234"),
        namespaces: list(&["Strada.Core.ECS", "Strada.Core.DI", "Strada.Core.Patterns"]),
        base_classes: name_map(&[
            ("systems", &["SystemBase", "JobSystemBase"]),
            ("patterns", &["Controller", "Service", "View"]),
        ]),
        attributes: name_map(&[("system", &["[StradaSystem]", "[ExecutionOrder(0)]"])]),
        interfaces: vec![
            interface("IComponent", "Strada.Core.ECS", &["Initialize", "Dispose"]),
            interface("ISystem", SYSTEMS, &["OnUpdate", "OnInitialize"]),
        ],
        enums: vec![EnumInfo {
            name: js("UpdatePhase"),
            namespace: js("Strada.Core.ECS"),
            values: list(&["Initialization", "Update", "LateUpdate", "FixedUpdate"]),
        }],
        classes: vec![
            class("SystemBase", SYSTEMS, &[], true),
            class("JobSystemBase", SYSTEMS, &["SystemBase"], true),
            class("BurstSystem<TJob, T1>", SYSTEMS, &["SystemBase"], true),
            class("Controller", "Strada.Core.Patterns", &[], false),
        ],
        structs: vec![StructInfo {
            name: js("EntityRef"),
            namespace: js("Strada.Core.ECS"),
            base_types: list(&["IComponent"]),
        }],
        extracted_at: 1_774_519_200_000.0,
        source_path: "/tmp/strada-core".to_owned(),
        file_count: 42.0,
        ..empty_snapshot()
    }
}

fn mcp_snapshot() -> FrameworkApiSnapshot {
    let tool = |name: &str, description: &str, keys: &[&str]| ToolInfo {
        name: js(name),
        description: js(description),
        input_schema_keys: list(keys),
    };
    FrameworkApiSnapshot {
        package_id: "mcp".to_owned(),
        package_name: js("Strada.MCP"),
        namespaces: list(&["Strada.MCP"]),
        classes: vec![class("MCPBridge", "Strada.MCP", &[], false)],
        interfaces: Vec::new(),
        enums: Vec::new(),
        structs: Vec::new(),
        tools: vec![
            tool(
                "create_entity",
                "Create a new entity in the Unity scene",
                &["name", "components", "parent"],
            ),
            tool(
                "run_command",
                "Execute an editor command",
                &["command", "args"],
            ),
        ],
        resources: vec![ResourceInfo {
            name: js("scene-hierarchy"),
            uri: js("strada://scene/hierarchy"),
            description: js("Current scene hierarchy"),
        }],
        prompts: vec![PromptInfo {
            name: js("analyze-scene"),
            description: js("Analyze the current Unity scene"),
        }],
        source_language: "typescript".to_owned(),
        file_count: 15.0,
        ..test_snapshot()
    }
}

fn modules_snapshot() -> FrameworkApiSnapshot {
    let module = |name: &str, namespace: &str| class(name, namespace, &["ModuleBase"], false);
    FrameworkApiSnapshot {
        package_id: "modules".to_owned(),
        package_name: js("Strada.Modules"),
        namespaces: list(&["Strada.Modules.Networking", "Strada.Modules.UI"]),
        classes: vec![
            module("NetworkModule", "Strada.Modules.Networking"),
            module("UIModule", "Strada.Modules.UI"),
        ],
        interfaces: vec![interface(
            "INetworkTransport",
            "Strada.Modules.Networking",
            &["Send", "Receive"],
        )],
        enums: Vec::new(),
        structs: Vec::new(),
        file_count: 28.0,
        ..test_snapshot()
    }
}

fn abstract_systems(names: &[&str]) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        classes: names
            .iter()
            .map(|n| class(n, SYSTEMS, &["SystemBase"], true))
            .collect(),
        ..test_snapshot()
    }
}

struct Fixture {
    store: Rc<FrameworkKnowledgeStore>,
    _dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let (store, _dir) = temp_store();
        Self { store, _dir }
    }

    fn put(&self, snapshot: &FrameworkApiSnapshot) {
        self.store.store_snapshot(snapshot, None).unwrap();
    }

    fn provider(&self) -> FrameworkSchemaProvider {
        FrameworkSchemaProvider::new(Rc::clone(&self.store), None)
    }

    fn generator(&self) -> FrameworkPromptGenerator {
        FrameworkPromptGenerator::new(Rc::clone(&self.store), None, None)
    }
}

fn section(generator: &FrameworkPromptGenerator) -> Option<String> {
    generator
        .build_framework_knowledge_section()
        .unwrap()
        .map(|s| s.to_string_lossy())
}

/// The section of a store that holds these snapshots.
fn section_of(snapshots: &[FrameworkApiSnapshot]) -> String {
    let fixture = Fixture::new();
    for snapshot in snapshots {
        fixture.put(snapshot);
    }
    section(&fixture.generator()).unwrap()
}

fn has(found: &[JsString], name: &str) -> bool {
    found.contains(&js(name))
}

// ─── FrameworkSchemaProvider ────────────────────────────────────────────────

#[test]
fn get_system_base_classes_returns_static_when_store_empty() {
    run(async {
        let result = Fixture::new().provider().get_system_base_classes().unwrap();
        assert!(has(&result, "SystemBase"));
        assert!(has(&result, "JobSystemBase"));
        assert!(result.len() >= 2);
    });
}

#[test]
fn get_system_base_classes_returns_live_data_when_snapshot_available() {
    run(async {
        let fixture = Fixture::new();
        let provider = fixture.provider();
        let mut snapshot = abstract_systems(&[
            "SystemBase",
            "JobSystemBase",
            "BurstSystem<TJob, T1>",
            "ReactiveSystemBase",
        ]);
        snapshot.classes[0].base_types = Vec::new();
        fixture.put(&snapshot);
        provider.invalidate_cache();

        let result = provider.get_system_base_classes().unwrap();
        assert!(has(&result, "SystemBase"));
        assert!(has(&result, "JobSystemBase"));
        assert!(has(&result, "ReactiveSystemBase"));
        assert!(has(&result, "BurstSystem<TJob, T1>"));
    });
}

#[test]
fn get_burst_system_variants_returns_static_when_store_empty() {
    run(async {
        let result = Fixture::new()
            .provider()
            .get_burst_system_variants()
            .unwrap();
        assert!(result.len() >= 4);
        assert!(has(&result, "BurstSystem<TJob, T1>"));
        assert!(has(&result, "BurstSystem<TJob, T1, T2>"));
    });
}

#[test]
fn get_burst_system_variants_returns_live_data_when_snapshot_available() {
    run(async {
        let fixture = Fixture::new();
        let provider = fixture.provider();
        let classes = [
            "BurstSystem<TJob, T1>",
            "BurstSystem<TJob, T1, T2>",
            "BurstSystem<TJob, T1, T2, T3>",
            "BurstSystem<TJob, T1, T2, T3, T4>",
            "BurstSystem<TJob, T1, T2, T3, T4, T5>",
        ]
        .iter()
        .map(|n| class(n, SYSTEMS, &[], true))
        .collect();
        fixture.put(&FrameworkApiSnapshot {
            classes,
            ..test_snapshot()
        });
        provider.invalidate_cache();

        let result = provider.get_burst_system_variants().unwrap();
        assert_eq!(result.len(), 5);
        assert!(has(&result, "BurstSystem<TJob, T1, T2, T3, T4, T5>"));
    });
}

#[test]
fn get_pattern_base_classes_returns_static_fallback() {
    run(async {
        let result = Fixture::new()
            .provider()
            .get_pattern_base_classes()
            .unwrap();
        assert!(has(&result, "Controller"));
        assert!(has(&result, "Service"));
        assert!(has(&result, "View"));
        assert!(has(&result, "Model"));
        assert!(result.len() >= 4);
    });
}

#[test]
fn get_component_interface_returns_i_component() {
    run(async {
        let result = Fixture::new().provider().get_component_interface().unwrap();
        assert_eq!(result, js("IComponent"));
    });
}

#[test]
fn get_component_interface_returns_i_component_from_live_data() {
    run(async {
        let fixture = Fixture::new();
        let provider = fixture.provider();
        fixture.put(&test_snapshot());
        provider.invalidate_cache();

        assert_eq!(
            provider.get_component_interface().unwrap(),
            js("IComponent")
        );
    });
}

#[test]
fn get_namespaces_returns_static_when_store_empty() {
    run(async {
        let result = Fixture::new().provider().get_namespaces().unwrap();
        assert!(result.get("core").is_some());
        assert!(result.get("ecs").is_some());
        assert_eq!(result.get("core"), Some(&Value::from("Strada.Core.Core")));
    });
}

#[test]
fn get_namespaces_returns_live_namespaces_when_snapshot_available() {
    run(async {
        let fixture = Fixture::new();
        let provider = fixture.provider();
        fixture.put(&FrameworkApiSnapshot {
            namespaces: list(&[
                "Strada.Core.ECS",
                "Strada.Core.DI",
                "Strada.Core.Patterns",
                "Strada.Core.NewFeature",
            ]),
            ..test_snapshot()
        });
        provider.invalidate_cache();

        let result = provider.get_namespaces().unwrap();
        for (key, namespace) in [
            ("ecs", "Strada.Core.ECS"),
            ("di", "Strada.Core.DI"),
            ("patterns", "Strada.Core.Patterns"),
            ("newfeature", "Strada.Core.NewFeature"),
        ] {
            assert_eq!(result.get(key), Some(&Value::from(namespace)), "{key}");
        }
    });
}

#[test]
fn invalidate_cache_forces_re_read_from_store() {
    run(async {
        let fixture = Fixture::new();
        let provider = fixture.provider();
        let before = provider.get_system_base_classes().unwrap();
        assert!(has(&before, "SystemBase"));

        let mut snapshot = abstract_systems(&["SystemBase", "CustomSystemBase"]);
        snapshot.classes[0].base_types = Vec::new();
        fixture.put(&snapshot);

        let cached = provider.get_system_base_classes().unwrap();
        assert!(!has(&cached, "CustomSystemBase"));

        provider.invalidate_cache();
        let after = provider.get_system_base_classes().unwrap();
        assert!(has(&after, "CustomSystemBase"));
    });
}

// ─── The provider of the process (of the thread, here) ──────────────────────

#[test]
fn get_framework_schema_provider_returns_null_before_init() {
    assert!(get_framework_schema_provider().is_none());
}

#[test]
fn initialize_framework_schema_provider_sets_provider() {
    run(async {
        let fixture = Fixture::new();
        initialize_framework_schema_provider(Rc::clone(&fixture.store), None);
        assert!(get_framework_schema_provider().is_some());
    });
}

// ─── FrameworkPromptGenerator ───────────────────────────────────────────────

#[test]
fn build_framework_knowledge_section_returns_null_when_store_empty() {
    run(async {
        assert_eq!(section(&Fixture::new().generator()), None);
    });
}

#[test]
fn build_framework_knowledge_section_includes_core_section_when_available() {
    run(async {
        let result = section_of(&[test_snapshot()]);
        assert!(result.contains("Strada.Core Framework Knowledge"));
        assert!(result.contains("v1.0.0"));
        assert!(result.contains("42 files"));
    });
}

#[test]
fn build_framework_knowledge_section_includes_modules_section_when_available() {
    run(async {
        let result = section_of(&[modules_snapshot()]);
        assert!(result.contains("Strada.Modules Knowledge"));
        assert!(result.contains("Strada.Modules.Networking"));
        assert!(result.contains("NetworkModule"));
    });
}

#[test]
fn build_framework_knowledge_section_includes_mcp_section_with_tools() {
    run(async {
        let result = section_of(&[mcp_snapshot()]);
        assert!(result.contains("Strada.MCP Knowledge"));
        assert!(result.contains("MCP Tools"));
        assert!(result.contains("create_entity"));
        // Names only: the descriptions travel as tool schemas.
        assert!(!result.contains("Create a new entity in the Unity scene"));
        assert!(result.contains("run_command"));
    });
}

#[test]
fn build_framework_knowledge_section_caches_result() {
    run(async {
        let fixture = Fixture::new();
        let generator = fixture.generator();
        fixture.put(&test_snapshot());

        let first = section(&generator);
        assert_eq!(first, section(&generator));
    });
}

#[test]
fn invalidate_cache_forces_regeneration() {
    run(async {
        let fixture = Fixture::new();
        let generator = fixture.generator();
        fixture.put(&test_snapshot());
        assert!(section(&generator).is_some());

        fixture.put(&modules_snapshot());

        let cached = section(&generator).unwrap();
        assert!(!cached.contains("Strada.Modules Knowledge"));

        generator.invalidate_cache();
        let regenerated = section(&generator).unwrap();
        assert!(regenerated.contains("Strada.Core Framework Knowledge"));
        assert!(regenerated.contains("Strada.Modules Knowledge"));
    });
}

#[test]
fn core_section_includes_namespaces_and_base_classes() {
    run(async {
        let result = section_of(&[test_snapshot()]);
        for part in [
            "### Namespaces",
            "`Strada.Core.ECS`",
            "`Strada.Core.DI`",
            "### Base Classes (abstract)",
            "`SystemBase`",
            "`JobSystemBase`",
        ] {
            assert!(result.contains(part), "{part}");
        }
    });
}

#[test]
fn core_section_includes_interfaces_with_methods() {
    run(async {
        let result = section_of(&[test_snapshot()]);
        assert!(result.contains("### Interfaces"));
        assert!(result.contains("`IComponent`"));
        assert!(result.contains("Initialize, Dispose"));
    });
}

#[test]
fn core_section_includes_enums_with_values() {
    run(async {
        let result = section_of(&[test_snapshot()]);
        assert!(result.contains("### Enums"));
        assert!(result.contains("`UpdatePhase`"));
        assert!(result.contains("Initialization, Update, LateUpdate, FixedUpdate"));
    });
}

#[test]
fn core_section_includes_structs() {
    run(async {
        let result = section_of(&[test_snapshot()]);
        assert!(result.contains("### Structs"));
        assert!(result.contains("`EntityRef`"));
    });
}

#[test]
fn mcp_section_lists_tool_names_only_descriptions_and_params_live_in_the_tool_schemas() {
    run(async {
        let result = section_of(&[mcp_snapshot()]);
        assert!(result.contains("2 tools known to the framework: create_entity, run_command"));
        assert!(result.contains("Only the tools in THIS request's tool list can be called"));
        assert!(result.contains("it needs a live Unity Editor bridge;"));
        assert!(!result.contains("phase"));
        assert!(!result.contains("Create a new entity in the Unity scene"));
        assert!(!result.contains("Params:"));
        assert!(!result.contains("Execute an editor command"));
    });
}

#[test]
fn mcp_section_includes_resources() {
    run(async {
        let result = section_of(&[mcp_snapshot()]);
        assert!(result.contains("### MCP Resources"));
        assert!(result.contains("scene-hierarchy"));
        assert!(result.contains("`strada://scene/hierarchy`"));
    });
}

#[test]
fn mcp_section_includes_prompts() {
    run(async {
        let result = section_of(&[mcp_snapshot()]);
        assert!(result.contains("### MCP Prompts"));
        assert!(result.contains("**analyze-scene**"));
        assert!(result.contains("Analyze the current Unity scene"));
    });
}

#[test]
fn combines_all_three_package_sections() {
    run(async {
        let result = section_of(&[test_snapshot(), modules_snapshot(), mcp_snapshot()]);
        assert!(result.contains("Strada.Core Framework Knowledge"));
        assert!(result.contains("Strada.Modules Knowledge"));
        assert!(result.contains("Strada.MCP Knowledge"));
    });
}
