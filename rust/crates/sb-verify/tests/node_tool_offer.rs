//! `src/agents/autonomy/node-tool-offer.test.ts`.

use sb_verify::agents::autonomy::node_tool_offer::{
    NODE_CORE_TOOLS, NODE_SCOPE_MARKER, NodeToolOffer, is_node_scoped_task, select_node_tools,
};

const REGISTRY: &[&str] = &[
    "file_read",
    "file_write",
    "file_edit",
    "grep_search",
    "glob_search",
    "git_status",
    "git_commit",
    "unity_verify_change",
    "unity_delivery_measure",
    "unity_playthrough",
    "unity_generate_sprite",
    "unity_generate_mesh",
    "unity_generate_audio",
    "unity_bind_sprite",
    "unity_place_prefab",
    "unity_animation_play",
    "unity_navmesh_bake",
    "unity_my_assets_cloud",
    "unity_scene_build",
    "unity_prerender_frames",
    "strada_create_module",
    "strada_scaffold_feature",
    "code_quality",
];

fn select(text: &str) -> NodeToolOffer<&'static str> {
    select_node_tools(text, REGISTRY, |name| name)
}

#[test]
fn names_the_tools_in_the_text_keeps_their_family_and_the_core_withholds_the_rest() {
    let text = format!(
        "Call unity_delivery_measure, then unity_generate_sprite for the missing map symbols; \
     afterwards run unity_verify_change and commit.\n\n{NODE_SCOPE_MARKER}"
    );
    let offer = select(&text);
    assert!(offer.narrowed);
    assert_eq!(
        offer.named,
        [
            "unity_delivery_measure",
            "unity_generate_sprite",
            "unity_verify_change"
        ]
    );
    // strada_create_module is core: a node names what to build, not the generator.
    for n in [
        "unity_generate_sprite",
        "unity_generate_mesh",
        "unity_generate_audio",
        "unity_delivery_measure",
        "unity_verify_change",
        "file_read",
        "git_commit",
        "grep_search",
        "strada_create_module",
    ] {
        assert!(offer.offered.contains(&n), "{n}");
    }
    for n in [
        "unity_animation_play",
        "unity_navmesh_bake",
        "unity_my_assets_cloud",
        "strada_scaffold_feature",
        "code_quality",
        "unity_scene_build",
    ] {
        assert!(!offer.offered.contains(&n), "{n}");
    }
    assert!(offer.withheld > 5);
}

#[test]
fn a_node_that_names_no_tool_keeps_the_whole_offer_narrowing_on_a_guess_would_hide_the_tool() {
    let offer = select(&format!(
        "Write the migration that renames the field journal's legacy columns.\n\n{NODE_SCOPE_MARKER}"
    ));
    assert!(!offer.narrowed);
    assert_eq!(offer.offered.len(), REGISTRY.len());
    assert_eq!(offer.withheld, 0);
}

#[test]
fn matches_whole_identifiers_only() {
    let offer = select(&format!(
        "Run unity_verify_change_report and unity_bind_sprite. {NODE_SCOPE_MARKER}"
    ));
    assert_eq!(offer.named, ["unity_bind_sprite"]);
    assert!(offer.offered.contains(&"unity_verify_change")); // core, not named
}

#[test]
fn the_marker_decides_whether_a_task_is_node_scoped() {
    assert!(!is_node_scoped_task("do the thing"));
    assert!(is_node_scoped_task(&format!(
        "do the thing\n\n{NODE_SCOPE_MARKER}\nYou are executing ONE node"
    )));
    assert!(NODE_CORE_TOOLS.contains(&"unity_playthrough"));
}
