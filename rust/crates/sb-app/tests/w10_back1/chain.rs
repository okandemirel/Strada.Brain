//! Node, Rust and Node again on the same stores, and Rust, Node, Rust, beside the original alone.

use sb_replay::shadow::{Bench, Effects, Entry};

use super::common::{Engine, bench, one_turn};
use super::script::Web;
use super::{compare, rows, world};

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

pub fn run_chain(bench: &Bench, web: u16, engines: &[Engine]) -> Vec<Effects> {
    let input = rows::input(bench, web);
    let mut out = Vec::new();
    for (i, engine) in engines.iter().enumerate() {
        let side = engine.side();
        let script = |running: &mut sb_replay::shadow::Running<'_>| {
            one_turn(running, web, &format!("Question {i}?"), &format!("m{i}"))?;
            // A task that calls a tool, one call of which fails: error patterns, observations
            // and trajectories cross the change of engine too.
            let mut client = Web::open(running, web)?;
            client.rest(running)?;
            client.say(&rows::NOTES.into(), &format!("n{i}"), running)?;
            client.rest(running)?;
            Ok(())
        };
        let effects = if i == 0 {
            bench.drive(&side, &input, script)
        } else {
            bench.drive_here(&side, &input, None, script)
        }
        .unwrap_or_else(|e| panic!("step {i} ({}): {e}", engine.name()));
        out.push(effects);
    }
    out
}

/// Node, Node, Node beside the two chains with a Rust step in them: the same stores after every
/// step and as many warnings.
pub fn all() {
    use Engine::{Node, Rust};
    let chains = [[Node, Node, Node], [Node, Rust, Node], [Rust, Node, Rust]];
    let mut results = Vec::new();
    for chain in chains {
        let bench = bench().with_sink(rows::provider()).unwrap();
        let web = world::free_port();
        let steps = run_chain(&bench, web, &chain);
        let found: Vec<(compare::Stores, usize)> = steps
            .iter()
            .map(|effects| {
                (
                    compare::stores(effects, &bench, web),
                    complaints(effects).len(),
                )
            })
            .collect();
        results.push((chain, found));
    }
    let mut wrong = Vec::new();
    let Some((_, reference)) = results.first() else {
        return;
    };
    for (chain, found) in results.iter().skip(1) {
        let mut original_ran = false;
        for (i, (engine, ((a, warned), (b, warns)))) in
            chain.iter().zip(reference.iter().zip(found)).enumerate()
        {
            original_ran |= *engine == Node;
            let mut differences = compare::differences(a, b);
            // Tables the port leaves out are missing until the original has started once, and
            // the file of the vector index is the writer's own.
            if !original_ran {
                differences.retain(|d| !compare::of_a_left_out_table(d));
            }
            if *engine == Rust {
                differences.retain(|d| !compare::of_the_vector_index(d));
            }
            println!("chain {chain:?} step {i}: {} differences", differences.len());
            wrong.extend(
                differences
                    .into_iter()
                    .map(|d| format!("{chain:?} step {i}: {d}")),
            );
            if warns > warned {
                wrong.push(format!(
                    "{chain:?} step {i}: {warns} warnings and errors, the original {warned}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
