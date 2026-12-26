//! `core/tool-registry.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{Mock, Rig, declares};
use sb_config::config::config_types::Config;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Object;
use sb_nodehost::core::strada_mcp_tool_loader::{McpThrown, StradaMcpRuntimeStatus};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_security::security::read_only_guard::WRITE_TOOLS;
use sb_toolset::core::tool_registry::{
    McpRuntimeHandle, PartialToolMetadata, RegistryError, ToolCategory, ToolRegistry,
    ToolRegistryOptions, classify_runtime_tool_metadata,
};
use sb_values::common::constants::WRITE_OPERATIONS;

fn metadata() -> PartialToolMetadata {
    PartialToolMetadata {
        name: None,
        description: None,
        category: None,
        dangerous: None,
        requires_confirmation: None,
        read_only: None,
        read_only_inferred: None,
        dependencies: None,
        control_plane_only: None,
        requires_bridge: None,
        installed: None,
        available: None,
        availability_reason: None,
    }
}

fn of(category: ToolCategory) -> PartialToolMetadata {
    PartialToolMetadata {
        category: Some(category),
        ..metadata()
    }
}

/// `createMetadata()`.
fn code() -> PartialToolMetadata {
    PartialToolMetadata {
        dangerous: Some(false),
        read_only: Some(true),
        ..of(ToolCategory::Code)
    }
}

fn add(registry: &ToolRegistry, name: &str, metadata: Option<PartialToolMetadata>) {
    registry
        .register(Rc::new(Mock::new(name)), metadata)
        .unwrap();
}

fn names(registry: &ToolRegistry) -> Vec<String> {
    registry.get_all_tools().iter().map(|t| t.name()).collect()
}

fn start_with(registry: &ToolRegistry, config: &Config, options: ToolRegistryOptions) {
    let (registry, config) = (registry.clone(), config.clone());
    sb_rt::run(async move {
        registry.initialize(&config, options).await.unwrap();
        registry.wait_for_registrations().await.unwrap();
    })
    .unwrap();
}

fn initialized(world: &Rig, shell: bool) -> ToolRegistry {
    let mut config = world.config();
    config.shell_enabled = shell;
    let registry = world.registry();
    let started = registry.clone();
    sb_rt::run(async move {
        started
            .initialize(&config, ToolRegistryOptions::default())
            .await
            .unwrap();
    })
    .unwrap();
    registry
}

fn execute(
    registry: &ToolRegistry,
    name: &str,
    input: Object,
    context: ToolContext,
) -> (String, bool) {
    let (registry, name) = (registry.clone(), name.to_owned());
    let result = sb_rt::run(async move { registry.execute(&name, input, context).await })
        .unwrap()
        .unwrap();
    (
        result.content.to_string_lossy(),
        result.is_error == Some(true),
    )
}

#[test]
fn registers_shell_exec_when_shell_enabled_is_true() {
    let world = Rig::new("shell-on");
    assert!(initialized(&world, true).has("shell_exec"));
}

#[test]
fn does_not_register_shell_exec_when_shell_enabled_is_false() {
    let world = Rig::new("shell-off");
    assert!(!initialized(&world, false).has("shell_exec"));
}

#[test]
fn still_registers_other_tools_when_shell_is_disabled() {
    let world = Rig::new("shell-others");
    assert!(initialized(&world, false).get_available_tool_names().len() > 5);
}

#[test]
fn registers_git_branch_as_a_non_read_only_dangerous_tool_like_git_commit() {
    let world = Rig::new("git-branch");
    let meta = initialized(&world, false)
        .get_metadata("git_branch")
        .unwrap();
    assert!(!meta.read_only);
    assert!(meta.dangerous);
    assert!(meta.requires_confirmation);
}

#[test]
fn git_branch_is_in_the_name_based_write_operations_allowlist() {
    assert!(WRITE_OPERATIONS.contains(&"git_branch"));
}

#[test]
fn offers_branch_listing_as_its_own_read_only_tool() {
    let world = Rig::new("git-branch-list");
    let meta = initialized(&world, false)
        .get_metadata("git_branch_list")
        .expect("git_branch_list is registered");
    assert!(meta.read_only);
    assert!(!meta.dangerous);
    assert!(!meta.requires_confirmation);
    assert!(!WRITE_OPERATIONS.contains(&"git_branch_list"));
}

#[test]
fn registers_a_tool_and_retrieves_it_by_name() {
    let world = Rig::new("get");
    let registry = world.registry();
    let tool: Rc<dyn sb_contracts::agents::tools::tool_interface::ITool> =
        Rc::new(Mock::new("my_tool"));
    registry.register(tool.clone(), Some(code())).unwrap();

    assert!(registry.has("my_tool"));
    assert!(Rc::ptr_eq(&registry.get("my_tool").unwrap(), &tool));
}

#[test]
fn returns_undefined_for_an_unregistered_tool() {
    let world = Rig::new("absent");
    let registry = world.registry();
    assert!(registry.get("nonexistent").is_none());
    assert!(!registry.has("nonexistent"));
}

#[test]
fn throws_validation_error_on_duplicate_registration() {
    let world = Rig::new("duplicate");
    let registry = world.registry();
    add(&registry, "dup_tool", Some(code()));

    let error = registry
        .register(Rc::new(Mock::new("dup_tool")), Some(code()))
        .unwrap_err();
    assert!(matches!(error, RegistryError::AlreadyRegistered(_)));
    assert_eq!(error.to_string(), "Tool 'dup_tool' is already registered");
    assert_eq!(AppError::from(error).name, "ValidationError");
}

#[test]
fn registers_a_tool_without_metadata() {
    let world = Rig::new("bare");
    let registry = world.registry();
    add(&registry, "bare_tool", None);

    assert!(registry.has("bare_tool"));
    assert!(registry.get_metadata("bare_tool").is_none());
}

#[test]
fn stores_and_retrieves_full_metadata() {
    let world = Rig::new("full");
    let registry = world.registry();
    add(
        &registry,
        "meta_tool",
        Some(PartialToolMetadata {
            dangerous: Some(true),
            requires_confirmation: Some(true),
            read_only: Some(false),
            control_plane_only: Some(true),
            ..of(ToolCategory::Git)
        }),
    );

    let meta = registry.get_metadata("meta_tool").unwrap();
    assert_eq!(meta.category, ToolCategory::Git);
    assert!(meta.dangerous);
    assert!(meta.requires_confirmation);
    assert!(!meta.read_only);
    assert_eq!(meta.control_plane_only, Some(true));
    assert_eq!(meta.name, "meta_tool");
}

#[test]
fn applies_defaults_for_omitted_metadata_fields() {
    let world = Rig::new("defaults");
    let registry = world.registry();
    add(&registry, "defaults_tool", Some(of(ToolCategory::File)));

    let meta = registry.get_metadata("defaults_tool").unwrap();
    assert!(!meta.dangerous);
    assert!(!meta.requires_confirmation);
    assert!(meta.read_only);
    assert_eq!(meta.control_plane_only, Some(false));
    assert_eq!(meta.requires_bridge, Some(false));
    assert_eq!(meta.installed, Some(true));
    assert_eq!(meta.available, Some(true));
}

#[test]
fn returns_undefined_metadata_for_unregistered_tool() {
    let world = Rig::new("ghost");
    assert!(world.registry().get_metadata("ghost").is_none());
}

#[test]
fn exposes_a_read_only_metadata_map() {
    let world = Rig::new("map");
    let registry = world.registry();
    add(&registry, "map_tool", Some(code()));

    let map = registry.get_metadata_map();
    assert_eq!(map.len(), 1);
    assert_eq!(map[0].0, "map_tool");
}

#[test]
fn get_all_tools_returns_all_registered_tools() {
    let world = Rig::new("all");
    let registry = world.registry();
    add(&registry, "a", Some(code()));
    add(&registry, "b", Some(code()));
    assert_eq!(registry.get_all_tools().len(), 2);
}

#[test]
fn get_tool_names_returns_names_in_insertion_order() {
    let world = Rig::new("order");
    let registry = world.registry();
    add(&registry, "alpha", Some(code()));
    add(&registry, "beta", Some(code()));
    assert_eq!(names(&registry), ["alpha", "beta"]);
}

#[test]
fn count_returns_the_number_of_tools() {
    let world = Rig::new("count");
    let registry = world.registry();
    assert_eq!(registry.count(), 0);
    add(&registry, "one", Some(code()));
    assert_eq!(registry.count(), 1);
}

#[test]
fn excludes_tools_where_available_is_false() {
    let world = Rig::new("available");
    let registry = world.registry();
    for (name, available) in [("vis", true), ("hid", false)] {
        add(
            &registry,
            name,
            Some(PartialToolMetadata {
                available: Some(available),
                ..of(ToolCategory::Code)
            }),
        );
    }
    assert_eq!(registry.get_available_tool_names(), ["vis"]);
}

#[test]
fn returns_inventory_entries_for_every_tool() {
    let world = Rig::new("inventory");
    let registry = world.registry();
    add(
        &registry,
        "inv_tool",
        Some(PartialToolMetadata {
            dangerous: Some(true),
            read_only: Some(false),
            ..of(ToolCategory::Shell)
        }),
    );

    let inventory = registry.get_tool_inventory();
    assert_eq!(inventory.len(), 1);
    assert_eq!(inventory[0].metadata.name, "inv_tool");
    assert_eq!(inventory[0].r#type, "shell");
    assert!(inventory[0].metadata.dangerous);
}

#[test]
fn defaults_category_and_type_to_custom_and_builtin_when_metadata_is_absent() {
    let world = Rig::new("inventory-bare");
    let registry = world.registry();
    add(&registry, "no_meta", None);

    let entry = &registry.get_tool_inventory()[0];
    assert_eq!(entry.metadata.category, ToolCategory::Custom);
    assert_eq!(entry.r#type, "builtin");
}

#[test]
fn removes_a_registered_tool_and_returns_true() {
    let world = Rig::new("remove");
    let registry = world.registry();
    add(&registry, "rm_me", Some(of(ToolCategory::Code)));

    assert!(registry.unregister("rm_me"));
    assert!(!registry.has("rm_me"));
    assert!(registry.get_metadata("rm_me").is_none());
}

#[test]
fn returns_false_when_tool_does_not_exist() {
    let world = Rig::new("remove-ghost");
    assert!(!world.registry().unregister("ghost"));
}

#[test]
fn removes_tool_without_metadata_gracefully() {
    let world = Rig::new("remove-bare");
    let registry = world.registry();
    add(&registry, "bare_rm", None);
    assert!(registry.unregister("bare_rm"));
}

#[test]
fn registers_a_new_tool_when_none_exists() {
    let world = Rig::new("fresh");
    let registry = world.registry();
    registry
        .register_or_update(Rc::new(Mock::new("fresh")), Some(code()))
        .unwrap();
    assert!(registry.has("fresh"));
}

#[test]
fn replaces_an_existing_tool_without_throwing() {
    let world = Rig::new("evolve");
    let registry = world.registry();
    let mut second = Mock::new("evolve");
    second.description = "version 2".to_owned();

    registry
        .register_or_update(Rc::new(Mock::new("evolve")), Some(code()))
        .unwrap();
    registry
        .register_or_update(Rc::new(second), Some(of(ToolCategory::Shell)))
        .unwrap();

    assert_eq!(registry.get("evolve").unwrap().description(), "version 2");
    assert_eq!(
        registry.get_metadata("evolve").unwrap().category,
        ToolCategory::Shell
    );
}

#[test]
fn delegates_to_the_tools_execute_method() {
    let world = Rig::new("execute");
    let registry = world.registry();
    let tool = Mock::new("exec_tool");
    let calls = tool.calls.clone();
    registry.register(Rc::new(tool), Some(code())).unwrap();

    let mut input = Object::new();
    input.insert("arg", 1.0);
    let context = ToolContext {
        working_directory: "/tmp".to_owned(),
        ..ToolContext::default()
    };
    let (content, _) = execute(&registry, "exec_tool", input.clone(), context);

    assert_eq!(content, "executed exec_tool");
    assert_eq!(*calls.borrow(), [(input, String::new(), "/tmp".to_owned())]);
}

#[test]
fn returns_an_error_result_when_the_tool_is_not_found() {
    let world = Rig::new("missing");
    let (content, is_error) = execute(
        &world.registry(),
        "missing",
        Object::new(),
        ToolContext::default(),
    );
    assert!(is_error);
    assert!(content.contains("not found"));
}

#[test]
fn removes_all_tools_metadata_and_categories() {
    let world = Rig::new("clear");
    let registry = world.registry();
    add(&registry, "a", Some(of(ToolCategory::File)));
    add(&registry, "b", Some(of(ToolCategory::Git)));
    registry.clear().unwrap();

    assert_eq!(registry.count(), 0);
    assert!(registry.get_all_tools().is_empty());
    assert!(registry.get_metadata_map().is_empty());
}

#[test]
fn returns_null_when_no_mcp_runtime_is_loaded() {
    let world = Rig::new("no-status");
    assert!(
        world
            .registry()
            .get_strada_mcp_runtime_status()
            .unwrap()
            .is_none()
    );
}

/// `initialized(readOnlyMode)` of the read-only describe block.
fn guarded(world: &Rig, read_only: bool) -> ToolRegistry {
    let mut config = world.config();
    config.security.read_only_mode = read_only;
    let registry = world.registry();
    start_with(
        &registry,
        &config,
        ToolRegistryOptions {
            vault_registry: Some(VaultRegistry::new()),
            ..ToolRegistryOptions::default()
        },
    );
    registry
}

fn read_only_context() -> ToolContext {
    ToolContext {
        project_path: "/test/project".to_owned(),
        working_directory: "/test/project".to_owned(),
        read_only: true,
        ..ToolContext::default()
    }
}

#[test]
fn withholds_every_tool_whose_metadata_is_not_read_only_and_refuses_it_at_dispatch() {
    let (full_world, read_world) = (Rig::new("ro-full"), Rig::new("ro-read"));
    let full = guarded(&full_world, false);
    let read_only = guarded(&read_world, true);

    let writers: Vec<String> = names(&full)
        .into_iter()
        .filter(|name| full.get_metadata(name).map(|m| m.read_only) != Some(true))
        .collect();
    assert!(writers.iter().any(|n| n == "vault_write_note"));
    assert!(writers.iter().any(|n| n == "obsidian_append"));

    let offered = names(&read_only);
    for name in writers {
        assert!(
            !offered.contains(&name),
            "{name} is offered in read-only mode"
        );
        let mut input = Object::new();
        input.insert("path", "notes/x.md");
        input.insert("content", "x");
        let (content, is_error) = execute(&read_only, &name, input, read_only_context());
        assert!(is_error, "{name} ran in read-only mode");
        assert!(content.contains("read-only mode"), "{name}: {content}");
    }
}

#[test]
fn keeps_the_genuinely_read_only_tools_and_the_name_list_still_blocks_what_it_names() {
    let (full_world, read_world) = (Rig::new("ro-full2"), Rig::new("ro-read2"));
    let full = guarded(&full_world, false);
    let read_only = guarded(&read_world, true);

    let mut expected: Vec<String> = names(&full)
        .into_iter()
        .filter(|name| {
            full.get_metadata(name).map(|m| m.read_only) == Some(true)
                && !WRITE_TOOLS.contains(&name.as_str())
        })
        .collect();
    let mut offered = names(&read_only);
    expected.sort();
    offered.sort();
    assert_eq!(offered, expected);
    for name in [
        "file_read",
        "glob_search",
        "grep_search",
        "list_directory",
        "vault_search",
        "vault_status",
        "vault_graph_explore",
        "obsidian_search",
        "git_status",
        "git_log",
        "git_diff",
        "git_branch_list",
    ] {
        assert!(read_only.has(name), "{name} was withheld");
    }
    // Registered read-only, but writes bin/ and obj/.
    assert!(!read_only.has("dotnet_build"));
}

#[test]
fn classifies_unity_my_assets_cloud_as_a_write() {
    let (full_world, read_world) = (Rig::new("cloud-full"), Rig::new("cloud-read"));
    let full = guarded(&full_world, false);
    let meta = full
        .get_metadata("unity_my_assets_cloud")
        .expect("unity_my_assets_cloud is registered");
    assert!(!meta.read_only);
    assert!(meta.requires_confirmation);

    let read_only = guarded(&read_world, true);
    assert!(!read_only.has("unity_my_assets_cloud"));
    let mut input = Object::new();
    input.insert("action", "download");
    input.insert("productId", "123");
    let (content, is_error) = execute(
        &read_only,
        "unity_my_assets_cloud",
        input,
        read_only_context(),
    );
    assert!(is_error);
    assert!(content.contains("read-only mode"));
}

#[test]
fn does_not_trust_omitted_or_guessed_read_only_metadata() {
    let world = Rig::new("guessed");
    let mut config = world.config();
    config.security.read_only_mode = true;
    let registry = world.registry();
    start_with(&registry, &config, ToolRegistryOptions::default());

    let guessed = Mock::new("plugin_guessed_reader");
    let mut declared = Mock::new("plugin_declared_reader");
    declared.metadata = Some(declares(true));
    for tool in [guessed, declared] {
        let tool = Rc::new(tool);
        let classified =
            classify_runtime_tool_metadata(tool.as_ref(), ToolCategory::Custom).unwrap();
        registry.register(tool, Some(classified)).unwrap();
    }
    add(&registry, "bare_tool", None);
    add(&registry, "partial_tool", Some(of(ToolCategory::Code)));

    assert!(!registry.has("plugin_guessed_reader"));
    assert!(registry.has("plugin_declared_reader"));
    assert!(!registry.has("bare_tool"));
    assert!(!registry.has("partial_tool"));
}

#[test]
fn changes_nothing_when_read_only_mode_is_off() {
    let world = Rig::new("ro-off");
    let registry = world.registry();
    start_with(&registry, &world.config(), ToolRegistryOptions::default());
    add(&registry, "bare_tool", None);
    assert!(registry.has("bare_tool"));
    assert!(registry.has("file_write"));
}

#[derive(Default)]
struct Reconnect(RefCell<Vec<bool>>);

impl McpRuntimeHandle for Reconnect {
    fn get_status(&self) -> Result<StradaMcpRuntimeStatus, McpThrown> {
        Err(McpThrown::new("not asked here"))
    }

    fn try_lazy_reconnect(
        self: Rc<Self>,
        asked: bool,
    ) -> LocalFuture<'static, Result<bool, McpThrown>> {
        self.0.borrow_mut().push(asked);
        Box::pin(async { Ok(true) })
    }

    fn shutdown(&self) -> Result<(), McpThrown> {
        Ok(())
    }
}

#[test]
fn passes_on_whether_a_unity_bridge_reconnect_was_asked_for_by_a_person() {
    let world = Rig::new("reconnect");
    let registry = world.registry();
    let runtime = Rc::new(Reconnect::default());
    registry.set_strada_mcp_runtime(runtime.clone());

    sb_rt::run(async move {
        registry.try_strada_mcp_reconnect(true).await.unwrap();
        registry.try_strada_mcp_reconnect(false).await.unwrap();
    })
    .unwrap();

    assert_eq!(*runtime.0.borrow(), [true, false]);
}
