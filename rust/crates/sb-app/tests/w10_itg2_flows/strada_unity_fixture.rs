//! `strada-unity-fixture.test.ts`, ignored unless asked for (`-- --ignored`); the original is
//! behind `LOCAL_UNITY_FIXTURE_TESTS`.

#![allow(clippy::disallowed_methods)]

use std::path::Path;

use sb_codeintel::intelligence::analyzer::StradaAnalyzer;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::{self, Object, Value};
use sb_replay::TempDir;
use sb_testkit::test_helpers::create_tool_context;
use sb_testkit::tests::integration::nunit_results::parse_test_run;
use sb_unity::agents::tools::strada::analyze_project::AnalyzeProjectTool;
use sb_unity::agents::tools::strada::component_create::ComponentCreateTool;
use sb_unity::agents::tools::strada::mediator_create::MediatorCreateTool;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;
use sb_unity::agents::tools::strada::module_folders::CORE_INSTALL_PATH;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;

use super::support::run;

const HUB_EDITORS: &str = "/Applications/Unity/Hub/Editor";
const UNITY_TIMEOUT_SECS: u64 = 20 * 60;

struct UnityInstall {
    executable: String,
    version: String,
}

fn set(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// `a.localeCompare(b, undefined, { numeric: true })`, for editor version names.
fn version_key(version: &str) -> Vec<(u64, String)> {
    version
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            (
                digits.parse().unwrap_or(0),
                part.trim_start_matches(|c: char| c.is_ascii_digit())
                    .to_owned(),
            )
        })
        .collect()
}

/// `UNITY_PATH`, or the newest Unity 6000 editor Unity Hub installed.
fn resolve_unity_install() -> UnityInstall {
    if let Some(explicit) = set("UNITY_PATH") {
        assert!(Path::new(&explicit).exists(), "UNITY_PATH {explicit}");
        let version = std::env::var("UNITY_VERSION").ok().or_else(|| {
            let (_, rest) = explicit.split_once("Editor/")?;
            rest.split_once('/').map(|(v, _)| v.to_owned())
        });
        let version = version.filter(|v| !v.is_empty()).unwrap_or_else(|| {
            panic!("Set UNITY_VERSION: no editor version in UNITY_PATH {explicit}")
        });
        return UnityInstall {
            executable: explicit,
            version,
        };
    }
    let mut installed: Vec<String> = std::fs::read_dir(HUB_EDITORS)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|v| v.starts_with("6000."))
                .collect()
        })
        .unwrap_or_default();
    installed.sort_by_key(|v| version_key(v));
    installed.reverse();
    for version in installed {
        let executable = format!("{HUB_EDITORS}/{version}/Unity.app/Contents/MacOS/Unity");
        if Path::new(&executable).exists() {
            return UnityInstall {
                executable,
                version,
            };
        }
    }
    panic!(
        "No Unity 6000 editor under {HUB_EDITORS}. Set UNITY_PATH to a Unity 6000 editor binary before running this test."
    );
}

/// The checkout beside this repository, or the main checkout's sibling from a worktree.
fn resolve_strada_core_path() -> String {
    let repo = sb_testkit::tests::helpers::local_fixtures::repo_root();
    let mut candidates: Vec<String> = set("STRADA_CORE_PATH").into_iter().collect();
    candidates.push(format!("{repo}/../Strada.Core"));
    let common = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(&repo)
        .output();
    if let Ok(out) = common
        && out.status.success()
    {
        let common = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        candidates.push(format!("{}/../Strada.Core", sb_js::path::dirname(&common)));
    }
    candidates.push("/tmp/Strada.Core-audit".to_owned());
    candidates.push("/tmp/Strada.Core-ci".to_owned());
    candidates
        .into_iter()
        .find(|c| {
            Path::new(c).join("package.json").exists()
                && Path::new(c).join("manifest.json").exists()
        })
        .expect(
            "Strada.Core reference repo not found. Set STRADA_CORE_PATH before running this test.",
        )
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if [".git", "bin", "obj"].iter().any(|skip| name == *skip) {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to.join(&name));
        } else {
            std::fs::copy(entry.path(), to.join(&name)).unwrap();
        }
    }
}

fn parsed(path: &Path) -> Value {
    json::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The Test Framework version the editor ships with, so nothing has to be downloaded.
fn bundled_test_framework_version(executable: &str) -> String {
    let base = sb_js::path::dirname(&sb_js::path::dirname(executable));
    let manifest = format!(
        "{base}/Resources/PackageManager/BuiltInPackages/com.unity.test-framework/package.json"
    );
    std::fs::read_to_string(manifest)
        .ok()
        .and_then(|text| json::parse(&text).ok())
        .and_then(|v| {
            v.get("version")?
                .as_str()
                .map(sb_js::JsString::to_string_lossy)
        })
        .unwrap_or_else(|| "1.6.0".to_owned())
}

fn create_minimal_unity_project(project: &str, core: &str, unity: &UnityInstall) {
    for dir in [
        "Assets/Editor",
        "Assets/Modules",
        "Assets/Tests/EditMode",
        "Packages",
        "ProjectSettings",
    ] {
        std::fs::create_dir_all(format!("{project}/{dir}")).unwrap();
    }
    copy_tree(
        Path::new(core),
        Path::new(&format!("{project}/{CORE_INSTALL_PATH}")),
    );
    let manifest = parsed(&Path::new(core).join("manifest.json"));
    let mut dependencies = Object::new();
    if let Some(listed) = manifest.get("dependencies").and_then(Value::as_object) {
        for (name, version) in listed.iter() {
            if name.to_string_lossy().starts_with("com.unity.modules.") {
                dependencies.insert(name.clone(), version.clone());
            }
        }
    }
    dependencies.insert(
        "com.strada.core",
        Value::from(
            format!(
                "file:{}",
                CORE_INSTALL_PATH
                    .strip_prefix("Packages/")
                    .unwrap_or(CORE_INSTALL_PATH)
            )
            .as_str(),
        ),
    );
    dependencies.insert(
        "com.unity.test-framework",
        Value::from(bundled_test_framework_version(&unity.executable).as_str()),
    );
    let mut written = Object::new();
    written.insert("dependencies", Value::Object(dependencies));
    std::fs::write(
        format!("{project}/Packages/manifest.json"),
        json::stringify_pretty(&Value::Object(written), "  ").unwrap(),
    )
    .unwrap();
    std::fs::write(
        format!("{project}/ProjectSettings/ProjectVersion.txt"),
        format!("m_EditorVersion: {}\n", unity.version),
    )
    .unwrap();
}

/// The exit code, the log and the results file of one batch-mode test run.
fn run_unity_fixture(project: &str, executable: &str) -> (i32, String, String) {
    let log_path = format!("{project}/unity-fixture.log");
    let results_path = format!("{project}/unity-fixture-results.xml");
    // No `-quit`: the test runner owns the exit.
    let mut child = std::process::Command::new(executable)
        .args([
            "-batchmode",
            "-nographics",
            "-projectPath",
            project,
            "-runTests",
            "-testPlatform",
            "EditMode",
            "-testResults",
            &results_path,
            "-logFile",
            &log_path,
        ])
        .current_dir(sb_js::path::dirname(project))
        .env("UNITY_NOPROXY", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed().as_secs() > UNITY_TIMEOUT_SECS {
            child.kill().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let log = read(&log_path);
    let code = status.code().unwrap_or(-1);
    let lines: Vec<&str> = log.split('\n').collect();
    let tail = lines[lines.len().saturating_sub(200)..].join("\n");
    assert!(
        code == 0,
        "Unity fixture compile failed with exit code {code}.\n\nlog tail:\n{tail}"
    );
    (code, log, read(&results_path))
}

const ASMDEF: &str = r#"{
  "name": "Strada.Brain.UnityFixture.EditModeTests",
  "references": [
    "Game.Modules.Combat",
    "Strada.Core",
    "UnityEngine.TestRunner",
    "UnityEditor.TestRunner"
  ],
  "includePlatforms": [
    "Editor"
  ],
  "overrideReferences": true,
  "precompiledReferences": [
    "nunit.framework.dll"
  ],
  "autoReferenced": false,
  "defineConstraints": [
    "UNITY_INCLUDE_TESTS"
  ]
}"#;

const TEST_SCRIPT: &str = "using NUnit.Framework;
using Game.Modules.Combat;

namespace StradaFixture.Tests
{
    public class StradaFixtureGeneratedCodeTests
    {
        [Test]
        public void GeneratedTypes_AreLoadable()
        {
            var validatedTypes = new[]
            {
                typeof(CombatModuleConfig),
                typeof(ICombatService),
                typeof(CombatService),
                typeof(CombatController),
                typeof(CD_Combat),
                typeof(CombatConfig),
                typeof(CombatView),
                typeof(CombatMediator),
                typeof(CombatSystem),
                typeof(MovementSystem),
                typeof(MovementJobSystem),
                typeof(MovementBurstSystem),
                typeof(PositionComponent),
                typeof(VelocityComponent),
            };

            Assert.That(validatedTypes, Has.Length.EqualTo(14));
        }
    }
}
";

async fn created(tool: &dyn IToolBase, input: &str, context: &ToolContext) -> ToolExecutionResult {
    let input = json::parse(input).unwrap().as_object().cloned().unwrap();
    let result = tool.execute(input, context.clone()).await.unwrap();
    assert!(
        result.is_error.is_none(),
        "{}",
        result.content.to_string_lossy()
    );
    result
}

const COMPONENTS: &str = r#""query_components":["PositionComponent","VelocityComponent"]"#;

async fn generate_and_compile() {
    let unity = resolve_unity_install();
    let core = resolve_strada_core_path();
    let dir = TempDir::new().unwrap();
    let project = dir.path();
    create_minimal_unity_project(&project, &core, &unity);
    let context = ToolContext {
        project_path: project.clone(),
        working_directory: project.clone(),
        read_only: false,
        user_id: Some("test-user".to_owned()),
        chat_id: Some("test-chat".to_owned()),
        session_id: Some("strada-unity-fixture".to_owned()),
        ..create_tool_context()
    };

    let module = created(
        &ModuleCreateTool,
        r#"{"name":"Combat","path":"Assets/Modules/CombatModule","namespace":"Game.Modules.Combat","include_system":true,"include_service":true,"include_controller":true,"include_data":true,"include_view":true}"#,
        &context,
    )
    .await;
    // Written from the vendored Core's own templates, not the fallback.
    let templates = module
        .metadata
        .as_ref()
        .and_then(|m| m.extra.get("templates"))
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy);
    assert_eq!(templates.as_deref(), Some("core"));

    for name in ["Position", "Velocity"] {
        let input = format!(
            r#"{{"name":"{name}","path":"Assets/Modules/CombatModule/Scripts/Components/{name}Component.cs","namespace":"Game.Modules.Combat","fields":[{{"name":"Value","type":"float3"}}]}}"#
        );
        created(&ComponentCreateTool, &input, &context).await;
    }
    for (name, extra) in [
        ("Movement", ""),
        ("MovementJob", r#""base_class":"JobSystemBase","#),
        ("MovementBurst", r#""burst_component_count":2,"#),
    ] {
        let input = format!(
            r#"{{"name":"{name}","path":"Assets/Modules/CombatModule/Scripts/Systems/{name}System.cs","namespace":"Game.Modules.Combat",{extra}{COMPONENTS}}}"#
        );
        created(&SystemCreateTool, &input, &context).await;
    }
    created(
        &MediatorCreateTool,
        r#"{"name":"Combat","view_type":"CombatView","path":"Assets/Modules/CombatModule/Scripts/Views/CombatMediator.cs","namespace":"Game.Modules.Combat"}"#,
        &context,
    )
    .await;

    let tests = format!("{project}/Assets/Tests/EditMode");
    std::fs::write(
        format!("{tests}/Strada.Brain.UnityFixture.EditModeTests.asmdef"),
        ASMDEF,
    )
    .unwrap();
    std::fs::write(
        format!("{tests}/StradaFixtureGeneratedCodeTests.cs"),
        TEST_SCRIPT,
    )
    .unwrap();

    let analysis = StradaAnalyzer::new(project.clone())
        .analyze()
        .await
        .unwrap();
    assert!(
        analysis
            .modules
            .iter()
            .any(|m| m.class_name == "CombatModuleConfig")
    );
    for system in [
        "CombatSystem",
        "MovementSystem",
        "MovementJobSystem",
        "MovementBurstSystem",
    ] {
        assert!(
            analysis.systems.iter().any(|s| s.name == system),
            "{system}"
        );
    }
    for component in ["PositionComponent", "VelocityComponent"] {
        assert!(
            analysis.components.iter().any(|c| c.name == component),
            "{component}"
        );
    }
    assert!(
        analysis
            .asmdefs
            .iter()
            .any(|a| a.name == "Game.Modules.Combat")
    );

    let formatted = created(&AnalyzeProjectTool::new(None), "{}", &context).await;
    let content = formatted.content.to_string_lossy();
    for part in [
        "Strada Project Analysis",
        "CombatModuleConfig",
        "MovementBurstSystem",
    ] {
        assert!(content.contains(part), "{part}");
    }

    let (code, log, results) = run_unity_fixture(&project, &unity.executable);
    assert_eq!(code, 0);
    // The counts, not the substring: a red run contains "Passed" too.
    let outcome = parse_test_run(&results).unwrap().unwrap_or_else(|| {
        panic!(
            "no <test-run> in results XML:\n{}",
            results.chars().take(400).collect::<String>()
        )
    });
    assert!(outcome.total > 0.0);
    let lines: Vec<char> = log.chars().collect();
    let tail: String = lines[lines.len().saturating_sub(2000)..].iter().collect();
    assert_eq!(outcome.failed, 0.0, "failing tests:\n{tail}");
    assert_eq!(outcome.result, "Passed");
}

#[test]
#[ignore = "needs LOCAL_UNITY_FIXTURE_TESTS=1 and Unity"]
fn generates_a_strada_module_analyzes_it_and_compiles_in_unity() {
    run(generate_and_compile());
}
