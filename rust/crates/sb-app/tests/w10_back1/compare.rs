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
    of(effects, bench, web, |name| name.starts_with("home/memory/"))
}

/// As [`stores`], of everything a daemon leaves: the project's own stores and the rest of the
/// home too, without the log.
pub fn everything(effects: &Effects, bench: &Bench, web: u16) -> Stores {
    let wanted = |name: &str| {
        ["home/", "project/", "install/"]
            .iter()
            .any(|place| name.starts_with(place))
            && !name.ends_with(".log")
    };
    // A vault is named by a hash of where it lies, and a note by one of the run it tells of.
    let plain = |text: &str| {
        let text = replaced(text, r"(generic|knowledge):[0-9a-f]{8}", "<vault>");
        replaced(&text, r#"-[0-9a-f]{8}(?=$|[/ "]|\.md)"#, "-<hash>")
    };
    of(effects, bench, web, wanted)
        .into_iter()
        .map(|(name, lines)| {
            let mut lines: Vec<String> = lines
                .iter()
                .map(|line| {
                    let line = plain(line);
                    // The words of a full-text index, such hashes among them: its text is in
                    // the rows beside it, and the index is held against that text.
                    if name.ends_with("_fts_data") {
                        replaced(&line, r"X'.*'", "<words>")
                    } else {
                        line
                    }
                })
                .collect();
            lines.sort();
            (plain(&name), lines)
        })
        .collect()
}

fn of(effects: &Effects, bench: &Bench, web: u16, wanted: impl Fn(&str) -> bool) -> Stores {
    let mut out = Stores::new();
    for (name, lines) in super::normal::sections(effects, &[], places(bench, web)) {
        if !wanted(&name) || name.contains(".bak-") {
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
    agents_by_content(out)
}

/// A delegate's folder is named by a random id, whose number hangs on what was met before it:
/// it is named by its place among the folders instead, in the order of what they hold.
fn agents_by_content(stores: Stores) -> Stores {
    const FOLDER: &str = "home/memory/agents/<uuid ";
    fn split(name: &str) -> Option<(&str, &str)> {
        name.strip_prefix(FOLDER)?.split_once('>')
    }
    let mut held: BTreeMap<String, Vec<(String, Vec<String>)>> = BTreeMap::new();
    for (name, lines) in &stores {
        if let Some((number, rest)) = split(name) {
            let content = held.entry(number.to_owned()).or_default();
            // Not what the two engines write differently on purpose.
            let left_out = LEFT_OUT
                .iter()
                .any(|t| rest.ends_with(&format!(" rows {t}")));
            if (rest.contains(" rows ") && !left_out) || rest.ends_with("/vectors.f64") {
                content.push((rest.to_owned(), lines.clone()));
            }
        }
    }
    let mut order: Vec<_> = held.into_iter().collect();
    order.sort_by(|a, b| a.1.cmp(&b.1));
    stores
        .into_iter()
        .map(|(name, lines)| {
            let renamed = split(&name).map(|(number, rest)| {
                let place = order.iter().position(|(n, _)| n == number).unwrap();
                format!("home/memory/agents/<agent {place}>{rest}")
            });
            (renamed.unwrap_or(name), lines)
        })
        .collect()
}

/// Two runs that drew other ids for the same delegates are the same; another row is not.
pub fn delegates_are_told_apart_by_content() {
    let run = |folders: [(u8, &str); 2]| -> Stores {
        let of = |(n, row): (u8, &str)| {
            let name = format!("home/memory/agents/<uuid {n}>/memory.db rows memories");
            (name, vec![row.to_owned()])
        };
        agents_by_content(folders.map(of).into_iter().collect())
    };
    let first = run([(1, "a"), (9, "b")]);
    assert!(differences(&first, &run([(4, "b"), (11, "a")])).is_empty());
    assert_eq!(differences(&first, &run([(1, "a"), (9, "c")])).len(), 2);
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
pub const LEFT_OUT: [&str; 4] = [
    "solutions",
    "evolution_proposals",
    "patterns",
    "digest_state",
];

/// A difference over a table only Node makes: of its section, or of a line of the schema that
/// is the table or one of its indexes. Not of a row elsewhere whose text says the same word.
pub fn of_a_left_out_table(difference: &str) -> bool {
    let Some((section, line)) = difference
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
    else {
        return false;
    };
    LEFT_OUT.iter().any(|table| {
        section.ends_with(&format!(" rows {table}"))
            || section.ends_with(&format!(" table_info {table}"))
            || (section.ends_with(" schema") && line.contains(&format!(r#""tbl_name":"{table}""#)))
    })
}

/// The filter above lets nothing else through.
pub fn the_left_out_tables_hide_no_row() {
    for (difference, hidden) in [
        (
            r"[home/memory/daemon.db rows digest_state] only first",
            true,
        ),
        (
            r"[home/memory/agentdb/memory.db table_info patterns] only first",
            true,
        ),
        (
            r#"[home/memory/learning.db schema] only first: {"type":"index","name":"idx_solutions_pattern","tbl_name":"solutions","sql":"x"}"#,
            true,
        ),
        (
            r"[home/memory/tasks.db rows tasks] only first: 'Find patterns and solutions'",
            false,
        ),
        (
            r"[home/memory/learning.db rows error_patterns] only second: 'error_1'",
            false,
        ),
        (
            r#"[home/memory/learning.db schema] only first: {"type":"table","name":"instincts","tbl_name":"instincts","sql":"patterns"}"#,
            false,
        ),
    ] {
        assert_eq!(of_a_left_out_table(difference), hidden, "{difference}");
    }
}

/// A difference over which index wrote the vector file.
pub fn of_the_vector_index(difference: &str) -> bool {
    difference.contains("/hnsw/hnsw.index]")
        || (difference.contains("/hnsw/metadata.json]")
            && (difference.contains(r#": "indexFormat":"#)
                || difference.contains(r#": "quantizedVectors":"#)))
}
