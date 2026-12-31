//! Counterparts of the cases of `src/core/strada-mcp-tool-loader.test.ts`. The installs are
//! written to disk and loaded by the real helper.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/tool.rs"]
mod tool;

use std::fs;
use std::rc::Rc;

use common::TempDir;
use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::strada_deps::{DepsHost, StradaDepsCheckOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    ToolCategory, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_log::runtime_paths::{Env, Platform};
use sb_nodehost::core::strada_mcp_tool_loader::{
    Escape, LoadError, McpRawTool, McpToolMetadata, RuntimeConfig, StradaMcpRegistrationResult,
    StradaMcpRuntime, file_based_alternative, load_installed_strada_mcp_runtime, path_key_on,
    project_path_escape, register_strada_mcp_tools,
};
use sb_nodehost::helper::{HelperSpec, HelperStradaModules};
use tool::{FakeRegistry, FakeTool, answer, object};

fn raw(tools: &[Rc<FakeTool>]) -> Vec<Rc<dyn McpRawTool>> {
    tools
        .iter()
        .map(|t| t.clone() as Rc<dyn McpRawTool>)
        .collect()
}

fn declared(name: &str, category: &str, requires_bridge: bool) -> Rc<FakeTool> {
    let metadata = McpToolMetadata {
        category: Some(category.to_owned()),
        requires_bridge: Some(requires_bridge),
        dangerous: Some(false),
        read_only: Some(true),
        ..McpToolMetadata::default()
    };
    FakeTool::new(name, metadata, |_, _, _| answer("ran"))
}

#[test]
fn registers_unique_strada_mcp_tools_into_the_main_toolchain() {
    let registry = FakeRegistry::default();
    let tools = [declared("unity_scene_info", "unity-scene", false)];
    let result = register_strada_mcp_tools(&registry, &raw(&tools), None).unwrap();
    assert_eq!(
        result,
        StradaMcpRegistrationResult {
            registered: 1,
            skipped: 0,
            shadowed: Vec::new(),
        }
    );
    let registered = registry.registered.borrow();
    assert_eq!(registered.len(), 1);
    let metadata = &registered[0].1;
    assert_eq!(metadata.category, ToolCategory::Custom);
    assert_eq!(metadata.dangerous, Some(false));
    assert_eq!(metadata.read_only, Some(true));
    assert_eq!(metadata.dependencies, ["strada-mcp"]);
    assert_eq!(metadata.requires_bridge, Some(false));
}

#[test]
fn propagates_bridge_requirements_into_brain_tool_metadata() {
    let registry = FakeRegistry::default();
    let tools = [declared("unity_live_scene", "unity-scene", true)];
    register_strada_mcp_tools(&registry, &raw(&tools), None).unwrap();
    let registered = registry.registered.borrow();
    assert_eq!(registered.len(), 1);
    assert_eq!(registered[0].1.requires_bridge, Some(true));
}

#[test]
fn skips_tool_names_that_already_exist_in_the_registry() {
    let registry = FakeRegistry {
        taken: vec!["file_read".to_owned()],
        ..FakeRegistry::default()
    };
    let tools = [declared("file_read", "file", false)];
    let result = register_strada_mcp_tools(&registry, &raw(&tools), None).unwrap();
    assert_eq!(result.registered, 0);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.shadowed, ["file_read"]);
    assert!(registry.registered.borrow().is_empty());
}

#[test]
fn names_every_tool_that_lost_to_a_built_in_in_order() {
    let registry = FakeRegistry {
        taken: vec!["file_read".to_owned(), "file_write".to_owned()],
        ..FakeRegistry::default()
    };
    let tools = ["file_read", "unity_my_assets", "file_write"].map(|n| declared(n, "file", false));
    let result = register_strada_mcp_tools(&registry, &raw(&tools), None).unwrap();
    assert_eq!(result.shadowed, ["file_read", "file_write"]);
    assert_eq!(result.registered, 1);
}

#[test]
fn keeps_the_count_and_the_names_agreeing() {
    let registry = FakeRegistry {
        taken: ["a", "b", "c"].map(str::to_owned).to_vec(),
        ..FakeRegistry::default()
    };
    let tools = ["a", "b", "c"].map(|n| declared(n, "file", false));
    let result = register_strada_mcp_tools(&registry, &raw(&tools), None).unwrap();
    assert_eq!(result.skipped, result.shadowed.len());
    assert_eq!(result.skipped, 3);
}

/// The `file:` URL of an absolute path without characters that would need escaping.
fn file_url(path: &str) -> String {
    let path = path.replace('\\', "/");
    let slash = if path.starts_with('/') { "" } else { "/" };
    format!("file://{slash}{path}")
}

/// A helper that writes down every specifier `tsImport` is handed, on the way to the real tsx.
fn recording_helper(temp: &TempDir) -> (HelperSpec, String) {
    let log = temp.at("specifiers");
    let real = file_url(&format!(
        "{}/../../../node_modules/tsx/dist/esm/api/index.mjs",
        env!("CARGO_MANIFEST_DIR")
    ));
    let quoted = |text: &str| sb_js::json::stringify(&Value::from(text)).unwrap();
    let wrapper = temp.write(
        "tsx-api.mjs",
        &format!(
            "import {{ appendFileSync }} from \"node:fs\";\nimport * as real from {real};\nexport * from {real};\nexport function tsImport(specifier, options) {{\n  appendFileSync({log}, specifier + \"\\n\");\n  return real.tsImport(specifier, options);\n}}\n",
            real = quoted(&real),
            log = quoted(&log),
        ),
    );
    let host = format!("{}/nodehost/host.mjs", env!("CARGO_MANIFEST_DIR"));
    let script = temp.write(
        "host.mjs",
        &format!(
            "import {{ registerHooks }} from \"node:module\";\nregisterHooks({{\n  resolve(specifier, context, next) {{\n    if (specifier === \"tsx/esm/api\") return {{ url: {wrapper}, shortCircuit: true }};\n    return next(specifier, context);\n  }},\n}});\nawait import({host});\n",
            wrapper = quoted(&file_url(&wrapper)),
            host = quoted(&file_url(&host)),
        ),
    );
    let spec = HelperSpec {
        node: "node".to_owned(),
        script,
        cwd: None,
    };
    (spec, log)
}

/// This process, installed where `install_root` says.
fn host(temp: &TempDir, install_root: String) -> DepsHost {
    let mut env = Env::new();
    for name in ["PATH", "SystemRoot"] {
        if let Ok(value) = std::env::var(name) {
            env.insert(name.to_owned(), value);
        }
    }
    env.insert("HOME".to_owned(), temp.dir("home"));
    DepsHost {
        env,
        cwd: temp.dir("cwd"),
        install_root,
        platform: Platform::current(),
    }
}

fn config(project: &str, mcp_path: Option<String>, opted_in: Option<bool>) -> RuntimeConfig {
    RuntimeConfig {
        strada: StradaDependencyConfig {
            core_repo_url: String::new(),
            modules_repo_url: String::new(),
            mcp_repo_url: String::new(),
            mcp_path,
            mcp_allow_project_local: opted_in,
            core_path: None,
            modules_path: None,
            unity_bridge_port: 7691.0,
            unity_bridge_auto_connect: false,
            unity_bridge_timeout: 5_000.0,
            unity_editor_path: None,
            script_execute_enabled: false,
            reflection_invoke_enabled: false,
            framework_sync: None,
        },
        unity_project_path: project.to_owned(),
        read_only_mode: false,
        log_level: "info".to_owned(),
    }
}

async fn load(
    host: &DepsHost,
    config: RuntimeConfig,
    spec: HelperSpec,
) -> Result<Option<Rc<StradaMcpRuntime>>, LoadError> {
    let helper = sb_nodehost::helper::Helper::new(spec);
    let modules = Rc::new(HelperStradaModules(helper));
    load_installed_strada_mcp_runtime(host, config, modules, None::<StradaDepsCheckOptions>).await
}

const PACKAGE_JSON: &str = r#"{"name":"strada-mcp","version":"1.0.0","type":"module"}"#;

const REGISTRY_TS: &str = "export class ToolRegistry { tools: unknown[] = []; register(tool: unknown) { this.tools.push(tool); } }\n";

#[test]
fn loads_source_only_strada_mcp_installs_through_tsx_when_dist_is_missing() {
    let temp = TempDir::new("mcp-source");
    temp.write("pkg/package.json", PACKAGE_JSON);
    temp.write("pkg/src/tools/tool-registry.ts", REGISTRY_TS);
    temp.write(
        "pkg/src/security/path-guard.ts",
        "export function parseAllowedPaths(input: unknown): unknown[] {\n  return Array.isArray(input) ? input : [String(input)];\n}\n",
    );
    temp.write(
        "pkg/src/bootstrap.ts",
        r#"import { ToolRegistry } from "./tools/tool-registry.js";
import { parseAllowedPaths } from "./security/path-guard.js";

export function bootstrap(options: any) {
  const localRegistry = new ToolRegistry();
  void localRegistry;
  parseAllowedPaths(options.config.allowedPaths);
  return {
    tools: [{
      name: "mcp_echo",
      description: "Echo from source-only MCP",
      inputSchema: { type: "object", properties: {} },
      metadata: {
        category: "analysis",
        requiresBridge: false,
        dangerous: false,
        readOnly: true,
      },
      async execute() {
        return { content: "ok" };
      },
    }],
  };
}
"#,
    );
    let pkg = temp.at("pkg");
    let host = host(&temp, temp.dir("no-install/Strada.Brain"));
    let (spec, log) = recording_helper(&temp);
    sb_rt::run(async move {
        let project = temp.dir("project");
        let config = config(&project, Some(pkg.clone()), None);
        let runtime = load(&host, config, spec).await.unwrap().unwrap();
        assert_eq!(runtime.source().path.as_deref(), Some(pkg.as_str()));
        assert_eq!(runtime.tools().len(), 1);
        assert_eq!(runtime.tools()[0].name(), "mcp_echo");
        let specifiers = fs::read_to_string(&log).unwrap();
        assert!(specifiers.lines().count() > 0);
        for specifier in specifiers.lines() {
            assert!(specifier.starts_with("file://"), "{specifier}");
        }
        runtime.shutdown().unwrap();
        drop(temp);
    })
    .unwrap();
}

/// A minimal source-only package whose bootstrap leaves `probe` behind when it is imported.
fn write_probed_mcp(temp: &TempDir, root: &str, probe: &str) {
    temp.write(&format!("{root}/package.json"), PACKAGE_JSON);
    temp.write(&format!("{root}/src/tools/tool-registry.ts"), REGISTRY_TS);
    let probe = sb_js::json::stringify(&Value::from(probe)).unwrap();
    temp.write(
        &format!("{root}/src/bootstrap.ts"),
        &format!(
            "import {{ writeFileSync }} from \"node:fs\";\nwriteFileSync({probe}, \"ran\");\nexport function bootstrap() {{\n  return {{ tools: [] }};\n}}\n"
        ),
    );
}

fn ran(probe: &str) -> bool {
    std::path::Path::new(probe).exists()
}

#[test]
fn is_not_imported_until_the_operator_opts_in() {
    let temp = TempDir::new("mcp-project");
    let project = temp.dir("game");
    // No other copy anywhere: the refusal is the whole answer.
    let host = host(&temp, temp.at("no-install/Strada.Brain"));
    let probe = temp.at("probe");
    write_probed_mcp(&temp, "game/Packages/Submodules/Strada.MCP", &probe);
    sb_rt::run(async move {
        let package = temp.at("game/Packages/Submodules/Strada.MCP");
        for _ in 0..2 {
            let refused = load(&host, config(&project, None, None), common::helper_spec()).await;
            match refused {
                Err(LoadError::Untrusted(reason)) => {
                    assert!(reason.contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true"));
                }
                other => panic!("not refused: {}", other.is_ok()),
            }
        }
        assert!(!ran(&probe), "the project-local bootstrap ran");
        let opted_in = config(&project, None, Some(true));
        let runtime = load(&host, opted_in, common::helper_spec())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(runtime.source().path.as_deref(), Some(package.as_str()));
        assert!(ran(&probe));
        runtime.shutdown().unwrap();
        drop(temp);
    })
    .unwrap();
}

#[test]
fn loads_the_trusted_sibling_checkout_instead_and_names_the_copy_it_refused() {
    let temp = TempDir::new("mcp-fallback");
    let project = temp.dir("Game");
    let project_copy = temp.at("Game/Packages/Submodules/Strada.MCP");
    let sibling = temp.at("Strada.MCP");
    let (project_probe, sibling_probe) = (temp.at("project-probe"), temp.at("sibling-probe"));
    write_probed_mcp(&temp, "Game/Packages/Submodules/Strada.MCP", &project_probe);
    write_probed_mcp(&temp, "Strada.MCP", &sibling_probe);
    let host = host(&temp, temp.dir("Strada.Brain"));
    sb_rt::run(async move {
        let config = config(&project, None, None);
        let runtime = load(&host, config, common::helper_spec())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(runtime.source().path.as_deref(), Some(sibling.as_str()));
        assert!(!ran(&project_probe), "the project copy was imported");
        assert!(ran(&sibling_probe));
        let status = runtime.get_status().unwrap();
        assert_eq!(status.install_source, Some("sibling-checkout"));
        let (path, reason) = status.refused_copy.unwrap();
        assert_eq!(path, project_copy);
        assert!(reason.contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true"));
        runtime.shutdown().unwrap();
        drop(temp);
    })
    .unwrap();
}

const LEASE: &str = "/tmp/strada-workspaces/task-1";
const REAL: &str = "/Users/someone/Game";

fn leased() -> ToolContext {
    ToolContext {
        project_path: LEASE.to_owned(),
        source_project_path: Some(REAL.to_owned()),
        working_directory: LEASE.to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}

fn verify_tool() -> (Rc<FakeTool>, Rc<dyn ITool>) {
    let tool = declared("unity_playmode_verify", "unity", false);
    let registry = FakeRegistry::default();
    register_strada_mcp_tools(&registry, &raw(std::slice::from_ref(&tool)), None).unwrap();
    let registered = registry.get("unity_playmode_verify");
    (tool, registered)
}

fn run_leased(input: &[(&str, Value)]) -> (ToolExecutionResult, Rc<FakeTool>) {
    let input: sb_js::json::Object = input
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    sb_rt::run(async move {
        let (tool, registered) = verify_tool();
        let result = registered.execute(input, leased()).await.unwrap();
        (result, tool)
    })
    .unwrap()
}

/// `path.resolve`: on Windows a rooted path takes the drive of the working directory.
fn resolved(path: &str) -> String {
    sb_js::path::resolve(&[path], || {
        std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    })
}

#[test]
fn redirects_the_real_checkout_to_the_lease_runs_there_and_says_so() {
    let (result, tool) = run_leased(&[("projectPath", Value::from(REAL)), ("other", 1.0.into())]);
    assert_ne!(result.is_error, Some(true));
    let calls = tool.calls.borrow();
    assert_eq!(calls.len(), 1);
    let lease = resolved(LEASE);
    let expected = format!(r#"{{"projectPath":{},"other":1}}"#, quoted(&lease));
    assert_eq!(calls[0].0, object(&expected));
    let content = result.content.to_string_lossy();
    assert!(content.contains("is the real checkout"));
    assert!(content.contains(&format!("ran against {lease}")));
    assert!(content.contains("WITH this run's edits"));
    assert!(content.contains("ran"));
}

fn quoted(text: &str) -> String {
    sb_js::json::stringify(&Value::from(text)).unwrap()
}

#[test]
fn redirects_a_subtree_of_the_real_checkout_to_the_same_subtree_of_the_lease() {
    let below = format!("{REAL}/Assets/Scenes");
    let (_, tool) = run_leased(&[("projectPath", Value::from(below.as_str()))]);
    let expected = sb_js::path::join(&[&resolved(LEASE), "Assets", "Scenes"]);
    let calls = tool.calls.borrow();
    assert_eq!(
        calls[0].0,
        object(&format!(r#"{{"projectPath":{}}}"#, quoted(&expected)))
    );
}

fn escape(project_path: &str, project: &str, real: &str) -> Option<Escape> {
    let input = object(&format!(r#"{{"projectPath":{}}}"#, quoted(project_path)));
    project_path_escape(&input, project, Some(real))
}

#[test]
fn a_symlink_inside_the_lease_that_points_at_the_real_checkout_is_refused_not_redirected() {
    let temp = TempDir::new("lease-link");
    let real = temp.dir("Game");
    temp.dir("Game/Assets");
    let lease = temp.dir("lease");
    sb_log::node_fs::symlink(&real, &temp.at("lease/Linked")).unwrap();
    let redirected = |found: Option<Escape>, to: &str| match found {
        Some(Escape::Redirect { redirect, .. }) => assert_eq!(redirect, to),
        other => panic!("not redirected: {other:?}"),
    };
    // The lease's own link, named directly, resolves to the real tree: it is the real
    // checkout, and runs against the lease root instead.
    redirected(escape(&temp.at("lease/Linked"), &lease, &real), &lease);
    // The real checkout's twin path in the lease is the link: refused too.
    match escape(&temp.at("Game/Linked"), &lease, &real) {
        Some(Escape::Refuse { refuse }) => {
            assert!(refuse.to_string_lossy().contains("through a link"));
        }
        other => panic!("not refused: {other:?}"),
    }
    // A plain subtree of the real checkout still redirects.
    let plain = escape(&temp.at("Game/Assets"), &lease, &real);
    redirected(plain, &temp.at("lease/Assets"));
    // A symlinked lease root (macOS /var → /private/var) is still the lease.
    let canonical = fs::canonicalize(&lease).unwrap();
    let via_link = canonical.join("Assets");
    assert_eq!(escape(via_link.to_str().unwrap(), &lease, &real), None);
}

#[test]
fn canonical_paths_fold_case_on_case_insensitive_platforms_and_keep_it_on_linux() {
    assert_eq!(
        path_key_on("/Games/GAME/x", "win32"),
        path_key_on("/games/game/X", "win32")
    );
    assert_ne!(
        path_key_on("/Games/GAME/x", "linux"),
        path_key_on("/games/game/X", "linux")
    );
}

#[test]
fn a_bridge_refusal_for_a_scene_composition_tool_names_the_file_based_tool() {
    let gameobject = file_based_alternative("unity_create_gameobject");
    assert!(gameobject.contains("unity_place_prefab"));
    assert!(gameobject.contains("unity_bind_sprite"));
    assert!(file_based_alternative("unity_add_component").contains("unity_bind_sprite"));
    assert_eq!(file_based_alternative("unity_build_pipeline"), "");
}

#[test]
fn refuses_any_other_tree_too_without_the_lease_wording() {
    let (result, tool) = run_leased(&[("projectPath", Value::from("/elsewhere/Other"))]);
    assert_eq!(result.is_error, Some(true));
    assert!(
        !result
            .content
            .to_string_lossy()
            .contains("WITHOUT this run's edits")
    );
    assert!(tool.calls.borrow().is_empty());
}

#[test]
fn lets_the_run_s_own_project_and_its_subtrees_through_and_an_omitted_path() {
    sb_rt::run(async {
        let (tool, registered) = verify_tool();
        let below = format!("{LEASE}/Assets");
        for input in [Some(LEASE), Some(below.as_str()), None] {
            let text = input.map_or_else(
                || "{}".to_owned(),
                |p| format!(r#"{{"projectPath":{}}}"#, quoted(p)),
            );
            registered.execute(object(&text), leased()).await.unwrap();
        }
        assert_eq!(tool.calls.borrow().len(), 3);
    })
    .unwrap();
}
