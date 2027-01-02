//! `goals/decomposer-game-rules.test.ts`: what the planner's prompt says without being told.
//!
//! `is what bootstrap actually supplies` reads the boot wiring, which is not ported.

#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::decompose::prompt::{DecompositionContext, FallibleSection, Section};
use support::kit::{Mock, planner, propose};

const TASK: &str = "Build the game described in docs/design.md";

/// The system prompts of one proactive decomposition.
fn prompts_of(
    context: Option<DecompositionContext>,
    depth: f64,
    session: &str,
    task: &str,
) -> String {
    let provider = Mock::chat_of(&[r#"{"nodes":[{"id":"s1","task":"do it","dependsOn":[]}]}"#]);
    let decomposer = planner(provider.clone(), depth);
    if let Some(context) = context {
        decomposer.set_decomposition_context(context);
    }
    propose(&decomposer, session, task, DecomposeOptions::default()).unwrap();
    let systems: Vec<String> = provider.calls().into_iter().map(|c| c.system).collect();
    systems.join("\n")
}

fn prompt_for(task: &str) -> String {
    prompts_of(None, 3.0, "s", task)
}

fn says_all(prompt: &str, parts: &[&str]) {
    for part in parts {
        assert!(prompt.contains(part), "not in the prompt: {part}");
    }
}

fn section(text: Option<&'static str>) -> Option<Section> {
    Some(Rc::new(move || text.map(Into::into)))
}

fn inventory(text: Option<&'static str>) -> String {
    let mut context = DecompositionContext::new(1.0);
    context.project_inventory = section(text);
    prompts_of(Some(context), 3.0, "s", TASK)
}

fn framework(text: Option<&'static str>) -> String {
    let mut context = DecompositionContext::new(1.0);
    context.framework_knowledge =
        section(text).map(|s| Rc::new(move || Ok(s())) as FallibleSection);
    prompts_of(Some(context), 2.0, "build the game in the GDD", "")
}

#[test]
fn plans_the_play_through_driver_the_delivery_gate_resolves_with_the_work_it_drives() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "THE GAME MUST BE PLAYABLE BY THE FRAMEWORK",
            "Strada.Core.Play.IPlaythroughDriver",
            "Strada.Core.Play.ISessionCatalog",
            "not after it",
            "no suite or capture substitutes for it",
        ],
    );
}

#[test]
fn says_a_handheld_design_s_build_is_installed_and_watched_at_delivery() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "A HANDHELD BUILD IS ALSO RUN ON A DEVICE",
            "or asks for a phone or tablet and names no system (delivery then also builds a phone player",
            "unity_install_player",
            "a crash, an exception or an app that quits",
        ],
    );
}

#[test]
fn plans_a_requirement_a_ready_module_already_covers_as_a_use_of_that_module() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "A READY MODULE IS NOT REWRITTEN",
            "never as a module of your own that does the same thing",
            "Say in the plan which ready module each such requirement uses",
            "if none fits",
        ],
    );
}

#[test]
fn plans_the_registration_with_the_service_and_forbids_finding_things_by_name() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "NOTHING IS FOUND BY NAME AT RUN TIME",
            "GameObject.Find",
            "FindObjectOfType",
            "ModuleConfig.Configure",
            "builder.RegisterService<T>",
        ],
    );
}

#[test]
fn carries_what_the_project_already_holds_into_the_plan_when_there_is_something_to_carry() {
    let prompt = inventory(Some(
        "WHAT THIS PROJECT ALREADY HAS (measured from the tree just now, not claimed):\n- modules: Harbor",
    ));
    says_all(
        &prompt,
        &["WHAT THIS PROJECT ALREADY HAS", "- modules: Harbor"],
    );
}

#[test]
fn says_nothing_about_an_inventory_it_has_none_of() {
    let prompt = inventory(None);
    assert!(!prompt.contains("WHAT THIS PROJECT ALREADY HAS"));
}

#[test]
fn treats_a_design_document_plus_build_it_as_a_complete_instruction() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "may not be a developer",
            "Do not plan a goal whose output is a question",
            "they already gave you one",
        ],
    );
}

#[test]
fn never_makes_a_measurement_check_or_commit_its_own_goal_even_when_the_task_lists_it_as_a_step_measured_2026_09_09_whole_60_minute_node_budgets_on_run_unity_delivery_measure()
 {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "never its own sub-goal, even when the task lists it as a numbered step",
            "re-measure, verify and commit\" is ONE goal",
        ],
    );
}

#[test]
fn requires_the_plan_to_reach_something_playable_not_something_that_compiles() {
    let prompt = prompt_for(TASK);
    says_all(&prompt, &["not a library that compiles", "no test filter"]);
}

#[test]
fn has_the_plan_decide_which_modules_render_before_planning_them() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "Most modules are mechanics",
            "does not get one by default",
            "its own goals",
            "do not sprinkle rendering through every module",
        ],
    );
}

#[test]
fn asks_for_art_for_everything_the_design_names_with_or_without_a_schedule_section() {
    let prompt = prompt_for(
        "Build the tide-pool sorting game in TidePool_brief.md — one page of prose, no tables",
    );
    says_all(
        &prompt,
        &[
            "Every visible thing the design names",
            "characters, props, obstacles, backgrounds, interface pieces",
            "unity_my_assets_cloud",
            "unity_generate_sprite",
            "unity_generate_mesh",
            "unity_prerender_frames",
            "always the binding of that asset",
        ],
    );
}

#[test]
fn says_nothing_renders_by_itself_and_names_the_framework_s_bridge() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "deliberately NOT MonoBehaviours",
            "EntityMediator",
            "ViewSyncRunner",
        ],
    );
}

#[test]
fn asks_for_the_framework_to_be_used_without_demanding_every_subsystem() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &[
            "not merely started by it",
            "StradaLog",
            "you need not use every subsystem",
        ],
    );
}

#[test]
fn does_not_let_a_plan_end_at_writing_code() {
    let prompt = prompt_for(TASK);
    says_all(&prompt, &["Strada.MCP", "ends at \"write the code\""]);
}

#[test]
fn knows_a_prefab_nothing_references_is_invisible() {
    let prompt = prompt_for(TASK);
    says_all(
        &prompt,
        &["nothing references is invisible", "assign the references"],
    );
}

#[test]
fn refuses_to_call_a_scene_holding_only_a_bootstrapper_a_scene() {
    let prompt = prompt_for(TASK);
    says_all(&prompt, &["only a bootstrapper", "what the scene contains"]);
}

#[test]
fn plans_levels_as_work_when_the_design_has_levels() {
    let prompt = prompt_for(TASK);
    assert!(prompt.to_lowercase().contains("level"));
    says_all(&prompt, &["progression"]);
}

#[test]
fn does_not_accept_a_green_suite_as_proof_that_anything_was_drawn() {
    let prompt = prompt_for(TASK);
    says_all(&prompt, &["captured frame", "identical"]);
}

#[test]
fn plans_against_the_framework_as_it_actually_is_not_as_remembered() {
    let prompt = framework(Some(
        "## Strada.Core Framework Knowledge (live)\n- `Strada.Core.Sync`",
    ));
    says_all(
        &prompt,
        &[
            "Strada.Core Framework Knowledge (live)",
            "read from their own source",
        ],
    );
}

#[test]
fn says_nothing_extra_when_no_snapshot_has_been_taken_yet() {
    let prompt = framework(None);
    assert!(!prompt.contains("read from their own source"));
}

#[test]
fn the_mesh_tool_says_a_project_of_primitives_is_refused_at_delivery() {
    let description = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sb-unity/src/agents/tools/unity/mesh_generate/mesh.description.txt"
    ))
    .unwrap();
    says_all(
        &description,
        &[
            "delivery refuses a project whose models are nearly all primitives",
            "unless the design asks for such shapes",
        ],
    );
}
