//! `src/agents/autonomy/module-completeness.test.ts`: the case that drives the autonomy bundle.
//! The gate's own cases are ported in `sb-verify`.

#![allow(clippy::unwrap_used)]

use std::fs;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_autonomy_tracker::{
    CreateAutonomyBundleParams, create_autonomy_bundle,
};

mod the_gate_is_reachable_from_the_autonomy_bundle {
    use super::*;

    /// The bundle's prompt after a script was written into a module that has neither a
    /// `ModuleConfig` nor an asmdef.
    fn prompt_of(project_path: Option<String>) -> String {
        let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
            prompt: JsString::from("build a module"),
            iteration_budget: 10.0,
            strada_deps: Some(StradaDepsStatus {
                core_installed: true,
                core_path: Some("/proj/Packages/Submodules/Strada.Core".into()),
                modules_installed: true,
                modules_path: Some("/proj/Packages/Submodules/Strada.Modules".into()),
                ..StradaDepsStatus::default()
            }),
            project_path,
            ..CreateAutonomyBundleParams::default()
        })
        .unwrap();
        let mut input = Object::new();
        input.insert(
            "path",
            Value::from("Assets/Modules/TanneryModule/Scripts/Services/HarvestService.cs"),
        );
        bundle
            .strada_conformance
            .track_tool_call(
                "file_write",
                &input,
                false,
                &JsString::from("written"),
                None,
            )
            .unwrap();
        bundle
            .strada_conformance
            .get_prompt()
            .unwrap()
            .unwrap_or_default()
    }

    /// The original reads the guard's private options; here the path shows by what the guard
    /// reads under it.
    #[test]
    fn receives_a_project_path_so_it_is_not_inert() {
        let root = TempDir::new().unwrap();
        let services = root.join("Assets/Modules/TanneryModule/Scripts/Services");
        fs::create_dir_all(&services).unwrap();
        fs::write(format!("{services}/HarvestService.cs"), "class X {}").unwrap();

        let prompt = prompt_of(Some(root.path()));
        assert!(prompt.contains("STRADA MODULE INCOMPLETE"), "{prompt}");
        assert!(!prompt_of(None).contains("STRADA MODULE INCOMPLETE"));
    }
}
