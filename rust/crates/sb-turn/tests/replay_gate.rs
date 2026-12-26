//! Replays `gate.ts`: the chat write gate in scripted worlds.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/world.rs"]
mod world;

use sb_replay::{Outcome, TempDir};

#[test]
fn the_recorded_worlds_replay_equal() {
    let logs = TempDir::new().unwrap();
    let dir = logs.path();
    common::replay_named("gate", |case| {
        let (input, dir) = (case.input.clone(), dir.clone());
        Outcome::Ok(sb_rt::run(world::run_world(input, dir)).unwrap())
    });
}
