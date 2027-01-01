//! `src/agents/autonomy/generator-tools-count.test.ts`.

#![allow(clippy::unwrap_used)]

mod b_common;

use std::rc::Rc;

use b_common::{Nothing, object, run_call};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_verify::agents::autonomy::constants::{
    MUTATION_TOOLS, STRADA_GENERATOR_TOOLS, StallClass, stall_class_of,
};
use sb_verify::agents::autonomy::node_tool_offer::{
    NODE_CORE_TOOLS, NODE_SCOPE_MARKER, select_node_tools,
};
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};

const CORE: &str = "/proj/Packages/Submodules/Strada.Core";
const MCP_GENERATORS: [&str; 4] = [
    "strada_create_service",
    "strada_create_controller",
    "strada_create_model",
    "strada_scaffold_feature",
];
const BUILT_IN_GENERATORS: [&str; 4] = [
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
];
const MODULE_DIR: &str = "/proj/Assets/Modules/HarborModule";
const SERVICE_DIR: &str = "Assets/Modules/HarborModule/Scripts/Services";
const SERVICE_FILE: &str = "Assets/Modules/HarborModule/Scripts/Services/HarborService.cs";

fn core_file() -> String {
    format!("{CORE}/Runtime/Patterns/Service.cs")
}

/// A guard whose module folder holds `files`; every other folder is empty.
fn guard_with(files: &[&str], framework_paths_only: Option<bool>) -> StradaConformanceGuard {
    let files: Vec<String> = files.iter().map(|f| (*f).to_owned()).collect();
    // As the guard names it: `path.resolve`, which on Windows gives a drive and `\\`.
    let module_dir = sb_js::path::resolve(&[MODULE_DIR], || {
        std::env::current_dir()
            .map_or_else(|_| "/".to_owned(), |d| d.to_string_lossy().into_owned())
    });
    let deps = StradaDepsStatus {
        core_installed: true,
        core_path: Some(CORE.into()),
        mcp_installed: true,
        mcp_path: Some("/proj/Packages/Submodules/Strada.MCP".to_owned()),
        ..StradaDepsStatus::default()
    };
    StradaConformanceGuard::new(
        Some(deps),
        ConformanceGuardOptions {
            project_path: Some("/proj".to_owned()),
            framework_paths_only,
            list_dir: Some(Rc::new(move |dir: &str| {
                if dir == module_dir {
                    files.clone()
                } else {
                    Vec::new()
                }
            })),
            ..ConformanceGuardOptions::default()
        },
    )
}

fn guard() -> StradaConformanceGuard {
    guard_with(&[], None)
}

fn input(fields: &[(&str, &str)]) -> Object {
    fields.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
}

fn files_affected() -> Object {
    object(&format!(r#"{{"filesAffected":["{SERVICE_FILE}"]}}"#))
}

fn track(
    guard: &StradaConformanceGuard,
    tool: &str,
    call: &Object,
    is_error: bool,
    out: &str,
    metadata: Option<&Object>,
) {
    guard
        .track_tool_call(tool, call, is_error, &JsString::from(out), metadata)
        .unwrap();
}

fn hand(guard: &StradaConformanceGuard, tool: &str, path: &str) {
    track(guard, tool, &input(&[("path", path)]), false, "ok", None);
}

mod a_module_made_through_an_mcp_generator_is_a_module_the_rules_read {
    use super::*;

    fn held_to_the_module_rules(tool: &str) {
        let guard = guard_with(&["HarborService.cs"], None);
        let call = input(&[
            ("name", "Harbor"),
            ("namespace", "Game.Modules.Harbor"),
            ("path", SERVICE_DIR),
        ]);
        let out = format!("Created Harbor at {SERVICE_FILE}");
        track(&guard, tool, &call, false, &out, None);

        let prompt = guard.get_prompt().unwrap().unwrap_or_default();
        assert!(prompt.contains("STRADA MODULE INCOMPLETE"), "{prompt}");
        assert!(prompt.contains("Assets/Modules/HarborModule"), "{prompt}");
        // And it is the generator path, not a hand-written framework edit.
        assert!(!guard.needs_conformance_review());
    }

    #[test]
    fn strada_create_service_the_module_it_wrote_into_is_held_to_the_module_rules() {
        held_to_the_module_rules(MCP_GENERATORS[0]);
    }

    #[test]
    fn strada_create_controller_the_module_it_wrote_into_is_held_to_the_module_rules() {
        held_to_the_module_rules(MCP_GENERATORS[1]);
    }

    #[test]
    fn strada_create_model_the_module_it_wrote_into_is_held_to_the_module_rules() {
        held_to_the_module_rules(MCP_GENERATORS[2]);
    }

    #[test]
    fn strada_scaffold_feature_the_module_it_wrote_into_is_held_to_the_module_rules() {
        held_to_the_module_rules(MCP_GENERATORS[3]);
    }
}

mod a_generator_exempts_what_it_wrote_from_the_conformance_review_not_the_rest_of_the_run {
    use super::*;

    fn generate(guard: &StradaConformanceGuard, tool: &str) {
        let call = input(&[
            ("name", "HarborService"),
            ("namespace", "Game.Modules.Harbor"),
            ("path", SERVICE_DIR),
        ]);
        let out = format!("Created service HarborService (Service) at {SERVICE_FILE}");
        track(guard, tool, &call, false, &out, Some(&files_affected()));
    }

    fn later_hand_edit_needs_review(tool: &str) {
        let guard = guard();
        generate(&guard, tool);
        assert!(!guard.needs_conformance_review());

        hand(&guard, "file_edit", &core_file());
        assert!(guard.needs_conformance_review());
    }

    #[test]
    fn strada_create_service_a_later_hand_edit_of_framework_code_still_needs_the_review() {
        later_hand_edit_needs_review(MCP_GENERATORS[0]);
    }

    #[test]
    fn strada_create_controller_a_later_hand_edit_of_framework_code_still_needs_the_review() {
        later_hand_edit_needs_review(MCP_GENERATORS[1]);
    }

    #[test]
    fn strada_create_model_a_later_hand_edit_of_framework_code_still_needs_the_review() {
        later_hand_edit_needs_review(MCP_GENERATORS[2]);
    }

    #[test]
    fn strada_scaffold_feature_a_later_hand_edit_of_framework_code_still_needs_the_review() {
        later_hand_edit_needs_review(MCP_GENERATORS[3]);
    }

    #[test]
    fn strada_create_module_a_later_hand_edit_of_framework_code_still_needs_the_review() {
        later_hand_edit_needs_review("strada_create_module");
    }

    #[test]
    fn where_all_code_counts_as_framework_code_editing_what_the_generator_wrote_is_exempt_another_file_is_not()
     {
        let guard = guard_with(&[], Some(false));
        generate(&guard, "strada_create_service");

        hand(&guard, "file_edit", SERVICE_FILE);
        assert!(!guard.needs_conformance_review());

        hand(
            &guard,
            "file_write",
            &format!("{SERVICE_DIR}/HarborQueue.cs"),
        );
        assert!(guard.needs_conformance_review());
    }

    #[test]
    fn a_hand_edit_before_the_generator_is_not_covered_by_it_either() {
        let guard = guard();
        hand(&guard, "file_edit", &core_file());
        generate(&guard, "strada_create_controller");
        assert!(guard.needs_conformance_review());
    }

    #[test]
    fn the_tool_loop_hands_the_guard_the_results_metadata_a_file_the_module_call_kept_is_not_its_work()
     {
        // strada_create_module's text lists kept files beside created ones; only its metadata
        // tells them apart.
        let kept = format!("{SERVICE_DIR}/HarborQueue.cs");
        let mut guard = guard_with(&[], Some(false));
        let out = format!(
            "Module 'Harbor' completed\n\nCreated files:\n  {SERVICE_FILE}\n\nKept (already existed, left unchanged):\n  {kept}"
        );
        let metadata = object(&format!(
            r#"{{"createdFiles":["{SERVICE_FILE}"],"keptFiles":["{kept}"]}}"#
        ));
        run_call(
            &mut Nothing,
            &mut guard,
            "m",
            "strada_create_module",
            input(&[("name", "Harbor")]),
            &out,
            Some(metadata),
        );
        run_call(
            &mut Nothing,
            &mut guard,
            "e",
            "file_edit",
            input(&[("path", &kept)]),
            "ok",
            None,
        );
        assert!(guard.needs_conformance_review());
    }

    #[test]
    fn a_generator_that_failed_still_asks_for_the_review_until_one_succeeds() {
        let guard = guard();
        track(
            &guard,
            "strada_create_system",
            &input(&[("name", "Tide")]),
            true,
            "Error: query_components is required",
            None,
        );
        assert!(guard.needs_conformance_review());
        let path = "Assets/Modules/TideModule/Scripts/Systems/TideSystem.cs";
        track(
            &guard,
            "strada_create_system",
            &input(&[("name", "Tide"), ("path", path)]),
            false,
            &format!("System 'TideSystem' created at: {path}"),
            None,
        );
        assert!(!guard.needs_conformance_review());
    }
}

mod one_list_of_generators_shared {
    use super::*;

    fn all() -> impl Iterator<Item = &'static str> {
        BUILT_IN_GENERATORS.into_iter().chain(MCP_GENERATORS)
    }

    #[test]
    fn names_the_built_in_and_the_mcp_generators() {
        for tool in all() {
            assert!(STRADA_GENERATOR_TOOLS.contains(&tool), "{tool}");
        }
    }

    #[test]
    fn every_generator_is_a_mutation_and_progress_for_the_stall_check() {
        for tool in all() {
            assert!(MUTATION_TOOLS.contains(&tool), "{tool}");
            assert_eq!(
                stall_class_of(tool, Some(false)),
                StallClass::Progress,
                "{tool}"
            );
        }
    }
}

mod what_a_generator_wrote_arms_the_compile_gate {
    use super::*;

    fn result(content: &str, is_error: bool, metadata: Option<Object>) -> ToolResult {
        ToolResult {
            tool_call_id: "tc".into(),
            content: JsString::from(content),
            is_error: Some(is_error),
            metadata,
        }
    }

    fn tracked(tool: &str, call: &Object, result: &ToolResult) -> SelfVerification {
        let mut verifier = SelfVerification::new();
        verifier.track(tool, call, result).unwrap();
        verifier
    }

    #[test]
    fn an_mcp_generator_the_files_its_result_names() {
        for tool in MCP_GENERATORS {
            let verifier = tracked(
                tool,
                &input(&[
                    ("name", "HarborService"),
                    ("namespace", "Game.Modules.Harbor"),
                    ("path", SERVICE_DIR),
                ]),
                &result(
                    &format!("Created {tool} output at {SERVICE_FILE}"),
                    false,
                    Some(files_affected()),
                ),
            );
            assert!(verifier.needs_verification(), "{tool}");
            assert!(
                verifier
                    .get_state()
                    .pending_files
                    .iter()
                    .any(|f| f == SERVICE_FILE),
                "{tool}"
            );
        }
    }

    #[test]
    fn strada_create_module_the_files_it_created_not_the_ones_it_kept() {
        let module = |content: &str, metadata: String| {
            tracked(
                "strada_create_module",
                &input(&[("name", "Harbor")]),
                &result(content, false, Some(object(&metadata))),
            )
        };
        let made = module(
            &format!("Module 'Harbor' created successfully!\n\nCreated files:\n  {SERVICE_FILE}"),
            format!(r#"{{"createdFiles":["{SERVICE_FILE}"],"keptFiles":[]}}"#),
        );
        assert!(made.needs_verification());

        let kept = module(
            &format!(
                "Module 'Harbor' already exists\n\nKept (already existed, left unchanged):\n  {SERVICE_FILE}"
            ),
            format!(r#"{{"createdFiles":[],"keptFiles":["{SERVICE_FILE}"]}}"#),
        );
        assert!(!kept.needs_verification());
    }

    #[test]
    fn inside_a_batch_where_only_the_text_of_each_result_survives() {
        let call = object(
            r#"{"operations":[{"tool":"strada_create_controller","input":{"name":"HarborController","path":"Assets/Modules/HarborModule/Scripts/Controllers"}}]}"#,
        );
        let content = r#"{"results":[{"tool":"strada_create_controller","success":true,"content":"Created controller HarborController at Assets/Modules/HarborModule/Scripts/Controllers/HarborController.cs"}]}"#;
        let verifier = tracked("batch_execute", &call, &result(content, false, None));
        assert!(verifier.needs_verification());
    }

    #[test]
    fn a_generator_that_refused_wrote_nothing() {
        let verifier = tracked(
            "strada_create_service",
            &input(&[("name", "HarborService"), ("path", SERVICE_DIR)]),
            &result(&format!("Error: {SERVICE_FILE} already exists"), true, None),
        );
        assert!(!verifier.needs_verification());
    }
}

mod a_plan_node_is_always_offered_the_strada_create_tools {
    use super::*;

    #[test]
    fn a_node_that_names_only_other_tools_still_gets_every_strada_create() {
        let registry: Vec<&str> = [
            "file_read",
            "file_write",
            "unity_verify_change",
            "unity_generate_sprite",
            "unity_generate_mesh",
        ]
        .into_iter()
        .chain(BUILT_IN_GENERATORS)
        .chain(MCP_GENERATORS)
        .chain(["strada_analyze_project"])
        .collect();
        let node = format!(
            "Add the harbor's dock queue as a service; run unity_verify_change when done.\n\n{NODE_SCOPE_MARKER}"
        );
        let offer = select_node_tools(&node, &registry, |t| t);
        assert!(offer.narrowed);
        for tool in registry.iter().filter(|n| n.starts_with("strada_create_")) {
            assert!(offer.offered.contains(tool), "{tool}");
            assert!(NODE_CORE_TOOLS.contains(tool), "{tool}");
        }
        // The core set is the create tools, not the whole Strada family.
        assert!(!offer.offered.contains(&"strada_analyze_project"));
        assert!(!offer.offered.contains(&"unity_generate_mesh"));
    }
}
