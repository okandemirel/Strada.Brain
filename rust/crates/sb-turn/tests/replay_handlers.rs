//! Replays `W7-TURN2/handlers.ts`: both loops' end-turn and reflection handlers over scripted
//! providers. `SB_HELD_OUT_TURN2` names a folder with further recordings.
#![allow(clippy::unwrap_used)]

mod common_w7t2;

use std::path::PathBuf;

use common_w7t2::{lay_out_kiln, run_world};
use sb_replay::{Outcome, assert_replay};

#[test]
fn handler_worlds_replay() {
    let project = tempfile::tempdir().unwrap();
    let root = sb_log::node_fs::canonicalize(project.path()).unwrap();
    std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    std::fs::write(root.join("Assets/Scripts/Game.cs"), "class Game {}").unwrap();
    let root = root.to_string_lossy().into_owned();

    let played = tempfile::tempdir().unwrap();
    let kiln = sb_log::node_fs::canonicalize(played.path()).unwrap();
    lay_out_kiln(&kiln);
    let kiln = kiln.to_string_lossy().into_owned();

    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-turn/W7-TURN2/handlers.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_TURN2") {
        paths.push(PathBuf::from(dir).join("handlers.json"));
    }
    for path in paths {
        // Counted over the life of a process, as each recording was.
        sb_turn::agents::orchestrator_intervention_pipeline::review::verifier::reset_visibility_review_unavailable();
        let report = assert_replay(&path, |case| {
            Outcome::Ok(run_world(&case.input, &root, &kiln))
        });
        println!("{}: {report}", path.display());
    }
}
