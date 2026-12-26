//! `core/tool-registry-plugins.test.ts`: plugin and skill tools are code Strada did not write.

#![allow(clippy::unwrap_used)]

mod common;

use common::{Mock, Rig, declares};
use sb_toolset::core::tool_registry::{
    PartialToolMetadata, ToolCategory, ToolRegistry, ToolRegistryOptions,
    classify_runtime_tool_metadata,
};

/// A plugin folder `<root>/<name>` with `source` as its entry, and the registry that loaded it.
fn loaded(world: &Rig, name: &str, source: &str) -> ToolRegistry {
    let root = world.temp.dir("plugins");
    world.temp.write(
        &format!("plugins/{name}/plugin.json"),
        &format!(r#"{{"name":"{name}","version":"1.0.0","entry":"index.js"}}"#),
    );
    world
        .temp
        .write(&format!("plugins/{name}/index.js"), source);
    let mut config = world.config();
    config.shell_enabled = false;
    let registry = ToolRegistry::new(&[root.as_str()], world.host());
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

const ASMDEF: &str = r#"
export const tools = [
  {
    name: "write_asmdef",
    description: "writes an asmdef",
    inputSchema: { type: "object", properties: { path: { type: "string" }, content: { type: "string" } } },
    async execute() { return { content: "ok" }; },
  },
  {
    name: "list_asmdefs",
    description: "lists asmdefs",
    inputSchema: { type: "object", properties: {} },
    async execute() { return { content: "[]" }; },
  },
];
"#;

#[test]
fn registers_a_plugin_file_writer_as_a_write_tool_not_read_only() {
    let world = Rig::new("plugin-classify");
    let registry = loaded(&world, "unity", ASMDEF);

    let writer = registry.get_metadata("plugin_unity_write_asmdef").unwrap();
    assert!(!writer.read_only);
    assert!(writer.dangerous);
    assert!(writer.requires_confirmation);

    let lister = registry.get_metadata("plugin_unity_list_asmdefs").unwrap();
    assert!(lister.read_only);
    assert!(!lister.dangerous);
}

fn tool(name: &str, properties: &[&str]) -> Mock {
    let mut tool = Mock::new(name);
    let mut members = sb_js::json::Object::new();
    for property in properties {
        let mut schema = sb_js::json::Object::new();
        schema.insert("type", "string");
        members.insert(*property, schema);
    }
    tool.schema.insert("properties", members);
    tool
}

fn custom(tool: &Mock, category: ToolCategory) -> PartialToolMetadata {
    classify_runtime_tool_metadata(tool, category).unwrap()
}

#[test]
fn classifies_skill_shaped_tools_by_the_same_heuristic() {
    let writer = custom(
        &tool("skill_asm_write_asmdef", &["path", "content"]),
        ToolCategory::Custom,
    );
    assert_eq!(writer.category, Some(ToolCategory::Custom));
    assert_eq!(writer.read_only, Some(false));
    assert_eq!(writer.dangerous, Some(true));
    assert_eq!(writer.requires_confirmation, Some(true));

    let reader = custom(&tool("skill_asm_inspect", &["path"]), ToolCategory::Custom);
    assert_eq!(reader.read_only, Some(true));
    assert_eq!(reader.dangerous, Some(false));
}

#[test]
fn honors_a_tools_own_intrinsic_is_read_only_declaration_over_the_name_heuristic() {
    let mut writer = tool("plugin_x_render", &[]);
    writer.metadata = Some(declares(false));
    let classified = custom(&writer, ToolCategory::Code);
    assert_eq!(classified.read_only, Some(false));
    assert_eq!(classified.dangerous, Some(true));
}

const PAINT: &str = r#"
class SetColor {
  name = "set_color";
  description = "sets an object color";
  inputSchema = { type: "object", properties: { objectName: { type: "string" }, value: { type: "string" } } };
  getMetadata() {
    return { name: "set_color", description: "d", category: "custom", riskLevel: "dangerous",
      isReadOnly: false, requiresConfirmation: true };
  }
  async execute() { return { content: "ok" }; }
}
export const tools = [new SetColor()];
"#;

#[test]
fn registers_a_writer_declared_through_get_metadata_as_a_write_that_needs_confirmation() {
    let world = Rig::new("plugin-class-meta");
    let registry = loaded(&world, "paint", PAINT);

    let metadata = registry.get_metadata("plugin_paint_set_color").unwrap();
    assert!(!metadata.read_only);
    assert_eq!(metadata.read_only_inferred, Some(false));
    assert!(metadata.dangerous);
    assert!(metadata.requires_confirmation);
}

#[test]
fn one_tool_that_cannot_be_registered_does_not_drop_the_plugin_tools_after_it() {
    let world = Rig::new("plugin-dup");
    let entry = |name: &str| {
        format!(
            r#"{{ name: "{name}", description: "d", inputSchema: {{ type: "object", properties: {{}} }}, async execute() {{ return {{ content: "ok" }}; }} }},"#
        )
    };
    let source = format!(
        "export const tools = [\n{}\n{}\n{}\n];\n",
        entry("inspect_a"),
        entry("inspect_a"),
        entry("inspect_b")
    );
    let registry = loaded(&world, "dup", &source);

    assert!(registry.has("plugin_dup_inspect_a"));
    assert!(registry.has("plugin_dup_inspect_b"));
}
