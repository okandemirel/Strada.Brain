//! `src/agents/autonomy/conformance-design-doc.test.ts`: the case that drives the autonomy
//! bundle. The guard's own cases are ported in `sb-verify`.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_autonomy_tracker::{
    CreateAutonomyBundleParams, create_autonomy_bundle,
};
use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;

fn write(root: &TempDir, rel: &str, body: &str) -> String {
    let path = root.join(rel);
    fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

fn schedule(title: &str, rows: [(&str, &str); 2]) -> String {
    let rows: String = rows
        .iter()
        .map(|(stage, name)| format!("| {stage} | {name} | scheduled |\n"))
        .collect();
    format!(
        "# {title}\n\n## Features\n\n| Stage | Feature | Effect |\n| ----- | ------- | ------ |\n{rows}"
    )
}

/// Assembled, tested and sourced; docs/ holds only another game's design.
fn assembled_project() -> (TempDir, String) {
    let root = TempDir::new().unwrap();
    let module = "Assets/Modules/SurveyModule";
    let scripts = format!("{module}/Scripts");
    let code = write(
        &root,
        &format!("{scripts}/SurveyModuleConfig.cs"),
        "public class SurveyModuleConfig : ModuleConfig {}",
    );
    write(
        &root,
        &format!("{scripts}/Survey.asmdef"),
        r#"{"name":"Survey"}"#,
    );
    write(
        &root,
        &format!("{scripts}/SurveyView.cs"),
        "public class SurveyView : MonoBehaviour {}",
    );
    let tests = format!("{module}/Tests/Runtime/Survey.Tests");
    write(
        &root,
        &format!("{tests}/Survey.Tests.asmdef"),
        r#"{"name":"Survey.Tests"}"#,
    );
    write(
        &root,
        &format!("{tests}/SurveyTest.cs"),
        "public class SurveyTest { [Test] public void Boots() {} }",
    );
    let guid = "0123456789abcdef0123456789abcdef";
    write(
        &root,
        &format!("{module}/SurveyModuleConfig.asset"),
        "%YAML 1.1",
    );
    write(
        &root,
        &format!("{module}/SurveyModuleConfig.asset.meta"),
        &format!("guid: {guid}\n"),
    );
    write(
        &root,
        "Assets/Scenes/Survey.unity",
        &format!(
            "Camera:\n  m_Component: []\n--- !u!1 &1\nMonoBehaviour:\n  _gameConfig: {{fileID: 11400000, guid: {guid}, type: 2}}"
        ),
    );
    write(
        &root,
        "docs/GDD.md",
        &schedule(
            "Dungeon Game GDD",
            [("Floor 33", "Spike Trap"), ("Floor 47", "Lava Pit")],
        ),
    );
    (root, code)
}

mod a_campaign_runs_conformance_guard_reads_the_campaigns_gdd {
    use super::*;

    #[test]
    fn reaches_the_guard_through_the_runs_autonomy_bundle() {
        let (root, code) = assembled_project();
        let this_game = schedule(
            "Survey Game GDD",
            [("Cave 23", "Gas Vent"), ("Cave 38", "Crystal Seam")],
        );
        let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
            prompt: JsString::from("build the next sprint"),
            iteration_budget: 10.0,
            strada_deps: Some(StradaDepsStatus {
                core_installed: true,
                core_path: Some("/core".into()),
                modules_installed: true,
                modules_path: Some("/modules".into()),
                mcp_installed: true,
                mcp_path: Some("/mcp".to_owned()),
                mcp_version: Value::from("1.0.0"),
                ..StradaDepsStatus::default()
            }),
            project_path: Some(root.path()),
            design_doc: Some(RunDesignDoc {
                text: Some(this_game),
                path: None,
            }),
            ..CreateAutonomyBundleParams::default()
        })
        .unwrap();
        let guard = bundle.strada_conformance;
        for (tool, key, value) in [
            ("file_write", "path", code.as_str()),
            ("unity_my_assets_cloud", "query", "sprites"),
            ("unity_playmode_verify", "", ""),
        ] {
            let mut input = Object::new();
            if !key.is_empty() {
                input.insert(key, Value::from(value));
            }
            guard
                .track_tool_call(tool, &input, false, &JsString::new(), None)
                .unwrap();
        }

        let prompt = guard.get_prompt().unwrap().unwrap_or_default();
        assert!(prompt.contains("Gas Vent"), "{prompt}");
        assert!(!prompt.contains("Spike Trap"), "{prompt}");
    }
}
