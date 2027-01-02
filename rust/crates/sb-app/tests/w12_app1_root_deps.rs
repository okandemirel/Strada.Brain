//! W12-APP1, F370.2: what the root's orchestrator and a delegate's are handed, counted and named
//! on both sides (`rust/fixtures/sb-app/W12-APP1/root-deps.ts`). What the shared deps object
//! spreads into both is no key of either list, as in the original.
#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::collections::BTreeSet;

use sb_replay::Outcome;

/// The constructor's own arguments here, keys of the options object there.
const ARGUMENTS: [&str; 4] = ["providerManager", "tools", "channel", "projectPath"];

/// `env` is the process's own in the original, and `chat_work` reaches one store of the thread.
const NOT_AN_OPTION_THERE: [&str; 2] = ["env", "chat_work"];

fn snake(key: &str) -> String {
    if key == "toolMetadataByName" {
        return "live_tool_metadata".to_owned();
    }
    key.chars()
        .flat_map(|c| {
            c.is_ascii_uppercase()
                .then_some('_')
                .into_iter()
                .chain([c.to_ascii_lowercase()])
        })
        .collect()
}

/// The options a construction site sets one by one: `<name>.<option> = ..`.
fn set_by(path: &str, from: &str, to: &str, name: &str) -> BTreeSet<String> {
    let path = format!("{}/../{path}", env!("CARGO_MANIFEST_DIR"));
    let source = std::fs::read_to_string(&path).unwrap();
    let (_, site) = source.split_once(from).unwrap();
    let (site, _) = site.split_once(to).unwrap();
    let prefix = format!("{name}.");
    site.lines()
        .filter_map(|line| {
            let (option, rest) = line.trim().strip_prefix(&prefix)?.split_once(' ')?;
            rest.starts_with('=').then(|| option.to_owned())
        })
        .filter(|option| !NOT_AN_OPTION_THERE.contains(&option.as_str()))
        .collect()
}

#[test]
fn the_root_and_a_delegate_are_handed_the_options_the_original_hands_them() {
    let cases = sb_replay::load(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W12-APP1/root-deps.json"
    )))
    .unwrap();
    let recorded: Vec<BTreeSet<String>> = cases
        .iter()
        .map(|case| {
            let Outcome::Ok(keys) = &case.expect else {
                panic!("{}: recorded as a failure", case.name);
            };
            keys.as_array()
                .unwrap()
                .iter()
                .map(|key| key.as_str().unwrap().to_string_lossy())
                .filter(|key| !ARGUMENTS.contains(&key.as_str()))
                .map(|key| snake(&key))
                .collect()
        })
        .collect();
    let root = set_by(
        "sb-app/src/core/bootstrap/compose/agents.rs",
        "OrchestratorOptions::new(",
        "Orchestrator::new(options)",
        "options",
    );
    let delegate = set_by(
        "sb-orchestrate/src/agents/multi/delegation/delegation_manager/delegation_run.rs",
        "OrchestratorOptions::new(",
        "Ok(o)",
        "o",
    );
    assert_eq!(
        (root.len(), delegate.len()),
        (recorded[0].len(), recorded[1].len())
    );
    assert_eq!(root, recorded[0]);
    assert_eq!(delegate, recorded[1]);
}
