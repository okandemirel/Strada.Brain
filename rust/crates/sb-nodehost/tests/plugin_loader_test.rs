//! Counterparts of the cases of `src/agents/plugins/plugin-loader.test.ts`; the plugins are
//! imported and run by the real helper.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::rc::Rc;

use common::{TempDir, context, helper};
use sb_contracts::agents::tools::tool_interface::{ITool, get_tool_metadata};
use sb_js::json::{Object, Value, stringify};
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::helper::HelperPlugins;

fn loader(dir: &str) -> PluginLoader {
    PluginLoader::new(&[dir], Rc::new(HelperPlugins(helper())))
}

fn run(case: impl AsyncFnOnce(TempDir) + 'static) {
    let temp = TempDir::new("plugins");
    sb_rt::run(async move { case(temp).await }).unwrap();
}

async fn call(tool: &Rc<dyn ITool>) -> String {
    let result = tool.execute(Object::new(), context()).await.unwrap();
    result.content.to_string_lossy()
}

fn names(tools: &[Rc<dyn ITool>]) -> Vec<String> {
    tools.iter().map(|t| t.name()).collect()
}

fn manifest(name: Option<&str>, entry: Option<&str>) -> String {
    let mut json = Object::new();
    if let Some(name) = name {
        json.insert("name", name);
    }
    json.insert("version", "1.0.0");
    json.insert("description", "Test");
    if let Some(entry) = entry {
        json.insert("entry", entry);
    }
    stringify(&Value::Object(json)).unwrap()
}

fn entry(name: &str, description: &str, content: &str) -> String {
    format!(
        r#"
export const tools = [{{
  name: "{name}",
  description: "{description}",
  inputSchema: {{ type: "object", properties: {{}} }},
  execute: async () => ({{ content: "{content}" }}),
}}];
"#
    )
}

/// A plugin under `plugins/<folder>`; the path of `plugins`.
fn write_plugin(temp: &TempDir, folder: &str, name: &str, code: &str) -> String {
    temp.write(
        &format!("plugins/{folder}/plugin.json"),
        &manifest(Some(name), Some("index.mjs")),
    );
    temp.write(&format!("plugins/{folder}/index.mjs"), code);
    temp.at("plugins")
}

/// Loads `plugins` and expects nothing of it.
async fn expect_nothing(plugins: &str) {
    let tools = loader(plugins).load_all().await.unwrap();
    assert!(tools.is_empty());
}

#[test]
fn returns_empty_array_for_non_existent_directory() {
    run(async |temp| expect_nothing(&temp.at("does-not-exist")).await);
}

#[test]
fn returns_empty_array_for_empty_directory() {
    run(async |temp| expect_nothing(&temp.dir("plugins")).await);
}

#[test]
fn returns_namespaced_tools_from_a_valid_plugin() {
    run(async |temp| {
        let plugins = write_plugin(
            &temp,
            "my-plugin",
            "test-plugin",
            &entry("hello", "test", "hi"),
        );
        let tools = loader(&plugins).load_all().await.unwrap();
        assert_eq!(names(&tools), ["plugin_test-plugin_hello"]);
        assert_eq!(tools[0].description(), "test");
        assert_eq!(call(&tools[0]).await, "hi");
    });
}

#[test]
fn keeps_metadata_a_class_tool_declares_through_get_metadata_or_a_getter() {
    run(async |temp| {
        let code = r##"
const writer = (name) => ({
  name, description: "d", category: "custom", riskLevel: "dangerous",
  isReadOnly: false, requiresConfirmation: true,
});
const schema = { type: "object", properties: { objectName: { type: "string" }, value: { type: "string" } } };
class SetColor {
  #meta = writer("set_color");
  name = "set_color";
  description = "sets a color";
  inputSchema = schema;
  getMetadata() { return this.#meta; }
  async execute() { return { content: "ok" }; }
}
class Recolor {
  #meta = writer("recolor");
  name = "recolor";
  description = "recolors";
  inputSchema = schema;
  get metadata() { return this.#meta; }
  async execute() { return { content: "ok" }; }
}
class Broken {
  name = "tint";
  description = "tints";
  inputSchema = schema;
  getMetadata() { throw new Error("metadata unavailable"); }
  async execute() { return { content: "ok" }; }
}
export const tools = [new SetColor(), new Recolor(), new Broken()];
"##;
        let plugins = write_plugin(&temp, "cls", "cls", code);
        let tools = loader(&plugins).load_all().await.unwrap();
        assert_eq!(
            names(&tools),
            [
                "plugin_cls_set_color",
                "plugin_cls_recolor",
                "plugin_cls_tint"
            ]
        );
        for tool in &tools[..2] {
            let metadata = get_tool_metadata(tool.as_ref()).unwrap().unwrap();
            assert!(!metadata.is_read_only && metadata.requires_confirmation);
        }
        // A declaration that cannot be read is not an absent one: it lands on the side that
        // asks first.
        match get_tool_metadata(tools[2].as_ref()) {
            Ok(Some(metadata)) => {
                assert!(!metadata.is_read_only && metadata.requires_confirmation);
            }
            other => panic!("no declaration: {:?}", other.map(|m| m.is_some())),
        }
    });
}

#[test]
fn skips_non_directory_entries() {
    run(async |temp| {
        temp.write("plugins/stray-file.txt", "not a plugin");
        expect_nothing(&temp.at("plugins")).await;
    });
}

#[test]
fn throws_when_plugin_manifest_is_missing_name() {
    run(async |temp| {
        temp.write(
            "plugins/bad-plugin/plugin.json",
            &manifest(None, Some("index.mjs")),
        );
        temp.write("plugins/bad-plugin/index.mjs", "export const tools = [];");
        expect_nothing(&temp.at("plugins")).await;
    });
}

#[test]
fn throws_when_plugin_manifest_is_missing_entry() {
    run(async |temp| {
        temp.write(
            "plugins/bad-plugin/plugin.json",
            &manifest(Some("bad-plugin"), None),
        );
        expect_nothing(&temp.at("plugins")).await;
    });
}

#[test]
fn throws_when_entry_path_escapes_plugin_directory() {
    run(async |temp| {
        temp.write(
            "plugins/evil-plugin/plugin.json",
            &manifest(Some("evil-plugin"), Some("../../etc/passwd")),
        );
        expect_nothing(&temp.at("plugins")).await;
    });
}

#[test]
fn rejects_sibling_prefix_paths_that_only_look_like_they_stay_inside_the_plugin_directory() {
    run(async |temp| {
        temp.write(
            "plugins/evil-plugin-sibling/index.mjs",
            "export const tools = [];",
        );
        temp.write(
            "plugins/evil-plugin/plugin.json",
            &manifest(
                Some("evil-plugin"),
                Some("../evil-plugin-sibling/index.mjs"),
            ),
        );
        expect_nothing(&temp.at("plugins")).await;
    });
}

#[test]
fn rejects_symlinked_entry_files_that_resolve_outside_the_plugin_directory() {
    run(async |temp| {
        let outside = temp.write("outside/outside.mjs", "export const tools = [];");
        temp.write(
            "plugins/evil-plugin/plugin.json",
            &manifest(Some("evil-plugin"), Some("index.mjs")),
        );
        std::os::unix::fs::symlink(outside, temp.at("plugins/evil-plugin/index.mjs")).unwrap();
        expect_nothing(&temp.at("plugins")).await;
    });
}

#[test]
fn returns_loaded_plugins_after_load_all() {
    run(async |temp| {
        let code = entry("greet", "greet tool", "hello");
        let plugins = write_plugin(&temp, "my-plugin", "test-plugin", &code);
        let loader = loader(&plugins);
        loader.load_all().await.unwrap();
        let loaded = loader.get_loaded_plugins();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].manifest.name, "test-plugin");
        assert_eq!(
            loaded[0].manifest.json.get("version"),
            Some(&Value::from("1.0.0"))
        );
        assert_eq!(names(&loaded[0].tools), ["plugin_test-plugin_greet"]);
    });
}

#[test]
fn returns_empty_array_before_load_all_is_called() {
    run(async |temp| {
        assert!(loader(&temp.at("plugins")).get_loaded_plugins().is_empty());
    });
}

#[test]
fn refuses_a_plugin_name_providers_would_reject_in_a_tool_name() {
    run(async |temp| {
        let plugins = write_plugin(&temp, "spaced", "my plugin", &entry("hello", "d", "ok"));
        let loader = loader(&plugins);
        assert!(loader.load_all().await.unwrap().is_empty());
        assert!(loader.get_loaded_plugins().is_empty());
    });
}

#[test]
fn refuses_a_tool_name_outside_the_providers_alphabet() {
    run(async |temp| {
        let plugins = write_plugin(&temp, "dotted", "tools", &entry("do.thing", "d", "ok"));
        expect_nothing(&plugins).await;
    });
}

#[test]
fn refuses_a_tool_whose_registered_name_would_exceed_64_characters() {
    run(async |temp| {
        let code = entry(&"x".repeat(60), "d", "ok");
        let plugins = write_plugin(&temp, "long", "long-plugin-name", &code);
        expect_nothing(&plugins).await;
    });
}

#[test]
fn still_loads_a_well_named_plugin_beside_a_refused_one() {
    run(async |temp| {
        write_plugin(&temp, "spaced", "my plugin", &entry("hello", "d", "ok"));
        let code = entry("say-hello_2", "d", "ok");
        let plugins = write_plugin(&temp, "good", "good_plugin-1", &code);
        let tools = loader(&plugins).load_all().await.unwrap();
        assert_eq!(names(&tools), ["plugin_good_plugin-1_say-hello_2"]);
    });
}

#[test]
fn imports_each_plugin_once_per_reload_not_twice_prv_19() {
    run(async |temp| {
        // The imports are counted in a file: the module's globals live in the helper.
        let counter = temp.at("imports");
        let code = format!(
            "import {{ appendFileSync }} from \"node:fs\";\nappendFileSync({}, \"i\");\n{}",
            stringify(&Value::from(counter.as_str())).unwrap(),
            entry("hello", "d", "ok")
        );
        let plugins = write_plugin(&temp, "counted", "counted", &code);
        let imports = || sb_js::len16(&fs::read_to_string(&counter).unwrap());
        let loader = loader(&plugins);
        loader.load_all().await.unwrap();
        assert_eq!(imports(), 1);
        let tools = loader.reload_all().await.unwrap();
        assert_eq!(imports(), 2);
        assert_eq!(names(&tools), ["plugin_counted_hello"]);
        assert_eq!(loader.get_loaded_plugins().len(), 1);
    });
}

#[test]
fn reloads_updated_plugin_code_instead_of_reusing_stale_esm_cache() {
    run(async |temp| {
        let code = entry("hello", "v1", "v1");
        let plugins = write_plugin(&temp, "my-plugin", "test-plugin", &code);
        let loader = loader(&plugins);
        let initial = loader.load_all().await.unwrap();
        assert_eq!(call(&initial[0]).await, "v1");
        temp.write("plugins/my-plugin/index.mjs", &entry("hello", "v2", "v2"));
        let reloaded = loader.reload_plugin("test-plugin").await.unwrap();
        assert_eq!(reloaded[0].description(), "v2");
        assert_eq!(call(&reloaded[0]).await, "v2");
    });
}
