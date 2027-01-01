//! Node, Rust and Node again on the same stores, beside the original alone.

use sb_replay::shadow::{Bench, Effects, Entry};

use super::common::{Engine, chat_bench, one_turn};
use super::world;

/// The errors and warnings of the daemon's log lines.
pub fn complaints(effects: &Effects) -> Vec<String> {
    String::from_utf8_lossy(&effects.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&effects.stderr).lines())
        .filter(|l| {
            l.contains("[warn]")
                || l.contains("[error]")
                || l.contains("\"level\":\"warn\"")
                || l.contains("\"level\":\"error\"")
                || l.contains(" error")
                || l.contains(" warn")
        })
        .map(str::to_owned)
        .collect()
}

pub fn compared(bench: &Bench, web: u16, engines: &[Engine]) -> Vec<Vec<(String, Vec<String>)>> {
    run_chain(bench, web, engines)
        .iter()
        .map(|(effects, frames)| super::normal::sections(effects, frames, places(bench, web)))
        .collect()
}

pub fn places(bench: &Bench, web: u16) -> Vec<(String, &'static str)> {
    vec![
        (format!("{}/install/src", bench.root()), "<src>"),
        (format!("{}/src", world::repository()), "<src>"),
        (world::repository(), "<repo>"),
        (bench.root(), "<root>"),
        (bench.sink_origin().unwrap(), "<sink>"),
        (web.to_string(), "<web>"),
    ]
}

pub fn run_chain(bench: &Bench, web: u16, engines: &[Engine]) -> Vec<(Effects, Vec<String>)> {
    let input = world::input(&bench, web, &[]);
    let mut out = Vec::new();
    for (i, engine) in engines.iter().enumerate() {
        let side = engine.side();
        let mut frames = Vec::new();
        let script = |running: &mut sb_replay::shadow::Running<'_>| {
            frames = one_turn(running, web, &format!("Question {i}?"), &format!("m{i}"))?;
            Ok(())
        };
        let effects = if i == 0 {
            bench.drive(&side, &input, script)
        } else {
            bench.drive_here(&side, &input, None, script)
        }
        .unwrap_or_else(|e| panic!("step {i} ({}): {e}", engine.name()));
        out.push((effects, frames));
    }
    out
}

pub fn tree_names(effects: &Effects) -> Vec<String> {
    effects
        .tree
        .iter()
        .filter(|(_, e)| !matches!(e, Entry::Dir { .. }))
        .map(|(n, _)| n.clone())
        .filter(|n| !n.starts_with("project/") && !n.starts_with("install/"))
        .collect()
}

pub fn all() {
    use Engine::{Node, Rust};
    let bench = chat_bench();
    let web = world::free_port();
    let reference = compared(&bench, web, &[Node, Node, Node]);
    for chain in [[Node, Rust, Node], [Rust, Node, Rust]] {
        let steps = compared(&bench, web, &chain);
        for (i, (a, b)) in reference.iter().zip(&steps).enumerate() {
            let report = super::normal::report(a, b);
            println!("== {chain:?} step {i}: {} differences", report.len());
            for line in report {
                println!("   {}", line);
            }
        }
    }
}
