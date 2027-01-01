//! The original's recorded runs, played on the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_replay::{Case, Outcome, load, replay};

/// Real commands run side by side, scripted ones one after another, as in the recording.
fn play(mut cases: Vec<Case>) {
    // The real commands of the recordings are POSIX shell; `windows_spawn_test.rs` has the
    // real ones of Windows.
    cases.retain(|case| cfg!(unix) || case.op != "real");
    let cases = &cases[..];
    let inputs: Vec<(String, String, sb_js::json::Value)> = cases
        .iter()
        .map(|case| (case.name.clone(), case.op.clone(), case.input.clone()))
        .collect();
    let seen = sb_rt::run(async move {
        let inputs = Rc::new(inputs);
        let seen = Rc::new(RefCell::new(HashMap::new()));
        let next = Rc::new(Cell::new(0));
        let workers: Vec<_> = (0..6)
            .map(|_| {
                let (inputs, seen, next) = (inputs.clone(), seen.clone(), next.clone());
                sb_rt::start(async move {
                    while let Some((name, op, input)) = inputs.get(next.get()) {
                        next.set(next.get() + 1);
                        if op == "real" {
                            let got = common::run_real(input.clone()).await;
                            seen.borrow_mut().insert(name.clone(), got);
                        }
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.await;
        }
        for (name, op, input) in inputs.iter() {
            if op == "scripted" {
                let got = common::run_scripted(input.clone()).await;
                seen.borrow_mut().insert(name.clone(), got);
            }
        }
        Rc::new(seen.take())
    })
    .unwrap();
    let report = replay(cases, |case| Outcome::Ok(seen[&case.name].clone()));
    assert!(report.failed == 0, "{report}");
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-proc")
}

#[test]
fn every_recorded_scenario_plays_the_same() {
    // Another fixture, for inputs made after the port was written.
    let mut paths = vec![
        fixtures().join("scenarios.json"),
        fixtures().join("heldout.json"),
    ];
    if let Some(other) = std::env::var_os("SB_PROC_FIXTURE") {
        paths = vec![PathBuf::from(other)];
    }
    for path in paths {
        let cases = load(&path).unwrap();
        assert!(!cases.is_empty());
        play(cases);
    }
}

#[test]
#[cfg(target_os = "linux")]
fn what_linux_decides_plays_the_same() {
    play(load(&fixtures().join("linux.json")).unwrap());
}
