//! What the stores hold, comparably between two runs that drew other ids and times.

use std::collections::BTreeMap;

use sb_js::Regex;
use sb_replay::shadow::{Bench, Effects};

use super::world;

pub type Stores = BTreeMap<String, Vec<String>>;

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

fn replaced(line: &str, pattern: &str, with: &str) -> String {
    let mut regex = Regex::new(pattern, "g").unwrap();
    regex
        .replace_with(line, |_| with.to_owned())
        .expect("a pattern that matches")
}

/// The stores of the memory folder: definitions, rows (sorted) and the small state files. The
/// backup a boot makes of the learning store is named by its time and is left out.
pub fn stores(effects: &Effects, bench: &Bench, web: u16) -> Stores {
    let mut out = Stores::new();
    for (name, lines) in super::normal::sections(effects, &[], places(bench, web)) {
        if !name.starts_with("home/memory/") || name.contains(".bak-") {
            continue;
        }
        let mut lines: Vec<String> = lines
            .iter()
            .map(|line| {
                let line = replaced(line, r"<(uuid|task-id|token) \d+>", "<id>");
                // The drawn tail of a goal's or a campaign's id.
                let line = replaced(&line, r"goal_<epoch-ms>_[0-9a-z]+", "goal_<drawn>");
                let line = replaced(&line, r"campaign_<epoch-ms>_[0-9a-z]+", "campaign_<drawn>");
                // A history row is named by hashes over a campaign's id.
                let line = replaced(&line, r"hist_milestone_[0-9a-f_]+", "hist_<drawn>");
                // The bench's own folder, as a world's fingerprint spells it.
                let line = replaced(&line, r"sb_test_[0-9]+_[0-9]+", "sb_test_<n>");
                // An embedding of text that holds a drawn id is drawn too; the vector file is
                // compared as it is.
                let line = if name.ends_with("rows memories") {
                    replaced(&line, r"X'[0-9A-F]*'", "<embedding>")
                } else {
                    line
                };
                // A budget's owner is the process that holds it: its host and pid.
                if name.ends_with("rows budget_owners") {
                    replaced(&line, r"^'[^']*' \| \d+ \|", "<host> | <pid> |")
                } else if name.ends_with("rows web_identities") {
                    // The hash of a random token; its digits may read as a time before the
                    // rule for it is applied.
                    replaced(&line, r"X'[^']*'|<token-hash>", "<hash>")
                } else {
                    line
                }
            })
            .collect();
        lines.sort();
        out.insert(name, lines);
    }
    out
}

/// What only one of the two holds, a line each.
pub fn differences(a: &Stores, b: &Stores) -> Vec<String> {
    let mut out = Vec::new();
    let mut names: Vec<&String> = a.keys().chain(b.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        let empty = Vec::new();
        let (x, y) = (a.get(name).unwrap_or(&empty), b.get(name).unwrap_or(&empty));
        if a.contains_key(name) != b.contains_key(name) {
            let only = if a.contains_key(name) {
                "first"
            } else {
                "second"
            };
            out.push(format!("[{name}] only {only}"));
            continue;
        }
        let mut rest = y.clone();
        for line in x {
            match rest.iter().position(|l| l == line) {
                Some(at) => {
                    rest.remove(at);
                }
                None => out.push(format!("[{name}] only first: {line}")),
            }
        }
        out.extend(rest.iter().map(|l| format!("[{name}] only second: {l}")));
    }
    out
}

/// What the Rust engine leaves out on purpose (`w10_cmp1/expected.rs` says why for each).
pub const LEFT_OUT: [&str; 6] = [
    "solutions",
    "error_patterns_fts",
    "evolution_proposals",
    "patterns",
    "digest_state",
    "error_patterns_a",
];

/// A difference over a table only Node makes. A table, its indexes and triggers all name it,
/// and `error_patterns` itself is not one of them.
pub fn of_a_left_out_table(difference: &str) -> bool {
    let named = difference
        .replace("error_patterns_fts", "<fts>")
        .replace("error_patterns_a", "<fts>")
        .replace("error_patterns", "<kept>");
    [
        "<fts>",
        "solutions",
        "evolution_proposals",
        "digest_state",
        "patterns",
    ]
    .iter()
    .any(|table| named.contains(table))
}

/// A difference over which index wrote the vector file.
pub fn of_the_vector_index(difference: &str) -> bool {
    difference.starts_with("[home/memory/agentdb/hnsw/hnsw.index]")
        || (difference.starts_with("[home/memory/agentdb/hnsw/metadata.json]")
            && (difference.contains("indexFormat") || difference.contains("quantizedVectors")))
}
