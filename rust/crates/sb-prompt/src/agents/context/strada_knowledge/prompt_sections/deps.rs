//! Which Strada packages are available, so that the model does not invent APIs.

use sb_config::config::strada_deps::{
    FrameworkKind, StradaDepsStatus, describe_framework_checkout,
};
use sb_js::json::Value;
use sb_js::{DepthGuard, JsString, path, template_string};
use sb_values::agents::context::strada_work_division::STRADA_WORK_DIVISION;

use crate::error::PromptError;

#[derive(Default)]
pub struct DepsContextOptions<'a> {
    /// The project `file_read` is confined to. A source path outside it is not offered as one
    /// to read; without it every path is listed as found.
    pub project_path: Option<&'a str>,
    /// Whether a vault is registered under this name.
    pub vault_named: Option<&'a dyn Fn(&str) -> bool>,
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn resolve(p: &str) -> String {
    path::resolve(&[p], cwd)
}

/// `realpathSync.native(p)`, else `resolve(p)`.
fn real(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|r| r.to_string_lossy().into_owned())
        .unwrap_or_else(|_| resolve(p))
}

/// Whether `file_read` can open `target`: inside the project by its spelled or real form.
fn readable_in_project(target: &str, project_path: Option<&str>) -> bool {
    let Some(project) = project_path.filter(|p| !p.is_empty()) else {
        return true;
    };
    let inside = |root: String, child: String| {
        let rel = path::relative(&root, &child, cwd);
        rel.is_empty() || (!rel.starts_with("..") && !path::is_absolute(&rel))
    };
    inside(resolve(project), resolve(target)) || inside(real(project), real(target))
}

fn outside_source_note(label: &str, target: &str, options: &DepsContextOptions<'_>) -> String {
    let vault = if options.vault_named.is_some_and(|named| named(label)) {
        format!(" Look its API up by calling `vault_search` with vaultId \"{label}\".")
    } else {
        String::new()
    };
    format!(
        "Its source at {target} is outside this project, where file_read cannot open it.{vault}"
    )
}

/// `value || undefined`: a path that is there and not empty.
fn given(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.is_empty())
}

/// `"" + value` of a `string | null`.
fn shown(text: Option<&JsString>) -> String {
    text.map_or_else(|| "null".to_owned(), JsString::to_string_lossy)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Undefined => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn package(installed: bool, at: Option<&JsString>) -> String {
    if installed {
        format!("INSTALLED ({})", shown(at))
    } else {
        "NOT INSTALLED".to_owned()
    }
}

fn join_path(base: &str, segment: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        segment.trim_start_matches('/')
    )
}

/// The section about the Strada packages; empty without a status.
pub fn build_deps_context(
    status: Option<&StradaDepsStatus>,
    options: &DepsContextOptions<'_>,
) -> Result<String, PromptError> {
    let Some(status) = status else {
        return Ok(String::new());
    };
    let project = options.project_path;
    let version = if truthy(&status.mcp_version) {
        format!(
            " (v{})",
            template_string(&status.mcp_version, &mut DepthGuard::new(1000))?
        )
    } else {
        String::new()
    };
    let mcp_path = given(status.mcp_path.as_deref());

    let mut lines: Vec<String> = vec!["\n## Strada Package Status".to_owned()];
    lines.push(format!(
        "- strada.core: {}",
        package(status.core_installed, status.core_path.as_ref())
    ));
    lines.push(format!(
        "- strada.modules: {}",
        package(status.modules_installed, status.modules_path.as_ref())
    ));
    if status.mcp_installed {
        let at = mcp_path.map(|p| format!(" ({p})")).unwrap_or_default();
        lines.push(format!("- strada.mcp: INSTALLED{version}{at}"));
    } else {
        lines.push("- strada.mcp: NOT INSTALLED".to_owned());
    }
    if !status.core_installed {
        lines.push(
            "\nWARNING: Strada.Core is not installed. Limited assistance available.".to_owned(),
        );
    }
    if !status.modules_installed {
        lines.push(match &status.modules_checkout {
            Some(checkout) => {
                let source = if readable_in_project(&checkout.path, project) {
                    "Its source there may be read for reference.".to_owned()
                } else {
                    outside_source_note("Strada.Modules", &checkout.path, options)
                };
                format!(
                    "\nNote: {}. {source}",
                    describe_framework_checkout(FrameworkKind::Modules, checkout)
                )
            }
            None => "\nNote: Strada.Modules is not installed in this project.".to_owned(),
        });
        lines.push(
            "Project code cannot call its APIs until it is installed, and installing it is not a step of this task: \
Strada's dependency installer adds the package and its Packages/manifest.json line together, when the \
operator allows it (the setup wizard's project step, or the offer Strada makes in chat after installing \
Strada.Core). Files under Packages/Submodules/Strada.* and the Strada lines of Packages/manifest.json are \
refused to agents. If one of its modules would serve this task, build what the task needs in the game's \
own code and say in your result which module would replace it, so the operator can install it."
                .to_owned(),
        );
    }
    lines.push("\n## Framework Source Authority".to_owned());
    let core_path = status.core_path.as_ref().filter(|p| !p.is_empty());
    if status.core_installed
        && let Some(core) = core_path
    {
        let core = core.to_string_lossy();
        lines.push(format!("- Strada.Core authoritative source root: {core}"));
        if !readable_in_project(&core, project) {
            lines.push(format!(
                "- {}",
                outside_source_note("Strada.Core", &core, options)
            ));
        }
        lines.push("- For framework APIs and conventions, prefer the installed Strada.Core source and docs over memory.".to_owned());
    }
    if status.mcp_installed {
        mcp_lines(&mut lines, status, mcp_path, &version, options);
    }
    Ok(lines.join("\n") + "\n")
}

fn mcp_lines(
    lines: &mut Vec<String>,
    status: &StradaDepsStatus,
    mcp_path: Option<&str>,
    version: &str,
    options: &DepsContextOptions<'_>,
) {
    let project = options.project_path;
    // The loaded copy can be outside the project; the project's own copy, passed over for
    // loading, is still one file_read opens.
    let source = match mcp_path.filter(|p| readable_in_project(p, project)) {
        Some(p) => Some(p),
        None => status
            .mcp_refused
            .as_ref()
            .map(|r| r.path.as_str())
            .filter(|p| !p.is_empty() && readable_in_project(p, project)),
    };
    let primary = |root: &str| {
        format!(
            "Primary paths to inspect when needed: {}, {}, {}, {}, {}.",
            join_path(root, "README.md"),
            join_path(root, "src/tools"),
            join_path(root, "src/resources"),
            join_path(root, "src/prompts"),
            join_path(root, "src/bridge")
        )
    };
    let at = mcp_path.map(|p| format!(" at {p}")).unwrap_or_default();
    lines.push("\n### Strada.MCP".to_owned());
    lines.push(format!("Strada.MCP is installed{version}{at}."));
    lines.extend(
        [
            "Treat Strada.MCP as a first-class knowledge source inside the Strada toolchain, not as an external afterthought.",
            "Its installed source/docs are authoritative for MCP tool behavior, bridge contracts, prompts, and resources.",
            "Only MCP action tools that are executable in the current Brain runtime belong to the live worker tool surface. Bridge/runtime-limited MCP capabilities may still be authoritative docs/resources without being executable in this turn.",
        ]
        .map(str::to_owned),
    );
    lines.push(match mcp_path {
        None => "Inspect the installed Strada.MCP package root, especially README.md, src/tools, src/resources, src/prompts, and src/bridge.".to_owned(),
        Some(loaded) => match source {
            Some(own) if own == loaded => primary(loaded),
            Some(own) => format!(
                "The loaded copy is outside this project, where file_read cannot open it; the project's own copy at {own} can be read (it may be at another commit). {}",
                primary(own)
            ),
            None => outside_source_note("Strada.MCP", loaded, options),
        },
    });
    lines.extend(
        [
            "\n### Unity Compile Verification (CRITICAL)",
            "When the Unity bridge is connected, you MUST verify compilation after editing .cs files:",
            "1. After writing or editing any C# file (.cs, .csproj, .sln), call `unity_verify_change` to check compile status and console errors.",
            "2. If compile errors are found, use `unity_fix_compile_loop` to get diagnostics and fix recommendations, then apply fixes and re-verify.",
            "3. Use `unity_compile_status` for a quick compile check without full verification.",
            "4. NEVER declare a C# task complete without verifying Unity compilation succeeds.",
            "5. If the Unity bridge is disconnected, `unity_verify_change` still compiles headlessly — it needs no Editor. Do not reach for `dotnet_build`: a Unity project has no .sln until the Editor has been opened once, and it answers MSB1003.",
            "Unity console error analysis is a CORE function — not optional. Treat compile verification as mandatory as running tests.",
            "\n### Delivering a Game, Not a Library (CRITICAL)",
            "Compiling C# is the start of the job, not the end. A project with modules, assemblies and passing tests and no scene is a library; the user asked for a game.",
            "1. Before generating ANY art, model, texture or tool asset, ask what the user already owns: `unity_my_assets_cloud` (action 'purchases' or 'search') is the full purchased library — hundreds of packages when the Unity Link is set up — and 'download' fetches one; `unity_my_assets` sees only the few already downloaded to this machine. A package the user owns beats one that has to be made. Measured in a live campaign: a run asked only the local cache, read \"nothing fits\" and generated art while the purchased library sat unasked.",
            "2. If one fits, bring it in with `unity_import_asset_package`. It preserves each asset's .meta, which is what keeps the package's own references working — a copy without them arrives wired to nothing. Only generate an asset when nothing owned fits.",
            "3. A ModuleConfig CLASS does nothing until a ModuleConfig ASSET exists for it: the bootstrapper serializes asset references, not types.",
            "4a. To bind art and place prefabs, use `unity_bind_sprite` and `unity_place_prefab`: they edit the serialized files in Unity's own shape, need no Editor, and verify what they wrote — the delivery measurement counts exactly what they produce.",
            "4. NEVER hand-write a .unity scene or a .asset file. Measured: a run wrote scene YAML whose _gameConfig carried the right guid and the right fileID and `type: 3` instead of `type: 2`. Every static check passed — the reference is present and non-zero — and at runtime the bootstrapper saw null and logged \"No configuration assigned!\". One number, invisible on inspection, and the game does not start. `unity_scene_build` writes it correctly.",
            "5. Use `unity_scene_build` to assemble the scene from a spec: it creates the assets, GameObjects and prefabs, assigns serialized fields (including GameBootstrapper._gameConfig), and verifies on disk that each reference is a real link rather than a {fileID: 0} that looks like one. It needs no Editor open.",
            "6. Then call `unity_playmode_verify` to actually run the game headlessly. A wired scene is not a running one — a bootstrapper can initialize into a module that throws on its first frame, and the scene file reads identically either way.",
        ]
        .map(str::to_owned),
    );
    lines.push(format!("7. Keep a file under 200 lines. Strada.Core's shape exists to divide work — {STRADA_WORK_DIVISION} — and a class past that has usually stopped using it. A signal handler is the cheapest cut: it takes one action out whole, with its own test."));
    lines.push("8. A test run in which nothing executed is NOT a pass. Unity reports `result=\"Passed\" total=\"0\"` and exit 0 for a project whose test assemblies are empty; the question is always what ran, never how many failed.".to_owned());
}
