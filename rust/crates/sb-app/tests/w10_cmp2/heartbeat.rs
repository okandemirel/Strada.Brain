//! W12-CMP4: the reasoning loop's 30 s limit against the heartbeat's tick. Both daemons start
//! the heartbeat and then make the loop, which counts its 30 s from there. With a tick every
//! 10 s the third one falls at the limit, and reasons only if it is late by more than the loop
//! was made after the heartbeat: the original loads five modules in between, the port none. No
//! interval under 10 s is taken, so before and after the limit it is the first tick that falls.

use std::time::Duration;

use sb_replay::shadow::{Bench, Seed, ShadowError, Side};

use super::super::sink::Shared;
use super::super::stage::{Life, Record, Stage, T0};
use super::super::{daemon, home};
use super::{Way, done};

const TRIGGERS: &str = "# Triggers\n\n### watch notes\n\n- type: file-watch\n- path: Notes\n- action: Summarize the new note.\n- debounce: 200\n";

const SLOW: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/w10_cmp2/core-slow.mjs");

/// Both sides make the loop this much later: far more than a tick is late on a loaded machine,
/// so that the third tick falls short of the limit on both.
const DELAY: &str = "500";

/// A daemon that beats every `interval` ms, with a note for its first tick, watched past its
/// tick number `ticks` and not as far as the next.
fn beating(side: Side, bench: &Bench, web: u16, interval: u64, ticks: u64, slow: bool) -> Record {
    let interval_ms = interval.to_string();
    let mut env = vec![("STRADA_DAEMON_INTERVAL_MS", interval_ms.as_str())];
    let mut side = side;
    if slow {
        env.push((daemon::CORE_DELAY, DELAY));
        if side.program == "node" {
            let script = side.args.pop().expect("the script");
            side.args.extend(["--import".into(), SLOW.into(), script]);
        }
    }
    let mut input = home::input(bench, web, &env);
    input
        .files
        .push(("home/strada-home/Notes".to_owned(), Seed::Dir));
    input.files.push((
        "home/strada-home/HEARTBEAT.md".to_owned(),
        Seed::text(TRIGGERS),
    ));
    let mut stage = Stage::new(bench, side, input, web);
    let effects = done(stage.life(|life| {
        life.open()?;
        life.step("boot")?;
        std::fs::write(
            format!(
                "{}/home/strada-home/Notes/first.md",
                life.stage.bench.root()
            ),
            "An invented note.\n",
        )?;
        real_time_to(life, ticks * interval + 5_000)?;
        life.rest()?;
        life.step("the ticks")
    }));
    stage.finish(effects)
}

/// Lets the clock run on, unmoved, to `after` ms past the start of this life.
fn real_time_to(life: &mut Life<'_, '_, '_>, after: u64) -> Result<(), ShadowError> {
    while life.time() < T0 + after {
        std::thread::sleep(Duration::from_millis(100));
    }
    life.running.wait_for("the daemon", |_| true)
}

/// The first tick a second short of the limit: no decision.
pub fn before(side: Side, bench: &Bench, web: u16, _plan: &Shared, _way: Way) -> Record {
    beating(side, bench, web, 29_000, 1, false)
}

/// The third tick at the limit, both loops made half a second late: no decision yet.
pub fn at(side: Side, bench: &Bench, web: u16, _plan: &Shared, _way: Way) -> Record {
    beating(side, bench, web, 10_000, 3, true)
}

/// The first tick a second past the limit: one decision.
pub fn after(side: Side, bench: &Bench, web: u16, _plan: &Shared, _way: Way) -> Record {
    beating(side, bench, web, 31_000, 1, false)
}
