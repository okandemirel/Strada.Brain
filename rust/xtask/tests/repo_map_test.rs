//! `src/repo-map.test.ts`: holds rust/repo_map.yaml to the crates. The real-tree cases ask the
//! Rust map what the original asks the TypeScript one; the fixture cases run on a checkout of
//! four crates with the original's edges.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use common::{Said, World};
use sb_js::json::Value;
use xtask::ratchets::repo_map::{
    Card, Layout, ParsedMap, Ranked, Scan, check_map, parse_map, route, scan_crates, singulars,
    terms_of, write_depends_on,
};

const LAYOUT: Layout = Layout::rust();
const FIX: &str = "run cargo xtask repo-map --write";

// ---- the real tree ----

fn real_map() -> &'static ParsedMap {
    static MAP: OnceLock<ParsedMap> = OnceLock::new();
    MAP.get_or_init(|| {
        let path = checks_common::repository().join(LAYOUT.map_path);
        parse_map(&LAYOUT, &std::fs::read_to_string(path).unwrap())
    })
}

fn real_scan() -> &'static Scan {
    static SCAN: OnceLock<Scan> = OnceLock::new();
    SCAN.get_or_init(|| scan_crates(&checks_common::repository()).unwrap())
}

fn names_of(ranked: Vec<Ranked>) -> Vec<String> {
    ranked.into_iter().map(|r| r.name).collect()
}

fn real(query: &str) -> Vec<String> {
    names_of(route(&LAYOUT, &real_map().nodes, &[query]))
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn field<'a>(card: &'a Card, key: &str) -> Option<&'a Value> {
    card.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn strings(card: &Card, key: &str) -> Vec<String> {
    match field(card, key) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.to_string_lossy()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn every_src_module_has_a_card_and_every_card_matches_its_imports_files_and_contracts() {
    let map = real_map();
    let mut problems = map.problems.clone();
    problems.extend(check_map(
        &LAYOUT,
        &map.nodes,
        real_scan(),
        &checks_common::repository(),
    ));
    assert_eq!(problems, Vec::<String>::new(), "{FIX}");
    let cards = sorted(map.nodes.iter().map(|(n, _)| n.clone()).collect());
    assert_eq!(cards, real_scan().modules);
}

#[test]
fn agents_md_tells_every_agent_to_route_through_the_map_before_it_searches() {
    // AGENTS.md is the TypeScript tree's until the cut-over.
    let agents = std::fs::read_to_string(checks_common::repository().join("AGENTS.md")).unwrap();
    assert!(agents.contains("docs/architecture/repo_map.yaml"));
    assert!(agents.contains("node scripts/repo-map-doctor.mjs --route"));
}

#[test]
fn the_pre_push_gates_run_the_doctor_so_a_stale_map_is_caught_before_ci() {
    assert!(xtask::support::CHECK_TESTS.contains(&"repo_map_test"));
}

#[test]
fn every_foundation_module_exists_so_the_violation_rule_never_names_a_module_that_is_gone() {
    for m in LAYOUT.foundation {
        assert!(real_scan().modules.iter().any(|x| x == m), "{m}");
    }
}

#[test]
fn routes_a_task_phrase_an_agent_quotes_as_one_argument() {
    assert_eq!(
        real("campaign milestone").first().map(String::as_str),
        Some("campaign")
    );
}

#[test]
fn routes_a_natural_sentence_by_its_meaningful_words_never_by_filler_or_a_piece_of_a_word() {
    assert_eq!(
        real("the worktree lease is lost")
            .first()
            .map(String::as_str),
        Some("workspace")
    );
    let reset = real("auto-updater resets the branch");
    assert_eq!(reset.first().map(String::as_str), Some("app"));
    assert!(!reset.contains(&"config".to_owned()));
    assert_eq!(real("agents").first().map(String::as_str), Some("agent"));
    for filler in ["a", "in", "is", "the"] {
        assert_eq!(real(filler), Vec::<String>::new(), "{filler}");
    }
}

#[test]
fn routes_every_module_s_own_name_to_its_card_first_even_when_that_name_is_a_word_of_another_card_s_name()
 {
    for (name, _) in &real_map().nodes {
        assert_eq!(real(name).first(), Some(name), "{name}");
    }
}

#[test]
fn routes_every_class_an_entrypoint_exports_to_its_card() {
    let root = checks_common::repository();
    let mut exported = sb_js::jsre::fixed(r"^pub (?:struct|trait) (\w+)", "");
    let mut classes: Vec<(String, String)> = Vec::new();
    for (owner, card) in &real_map().nodes {
        for entry in strings(card, "entrypoints") {
            let source = std::fs::read_to_string(root.join(entry)).unwrap();
            for line in source.lines() {
                let line: Vec<u16> = line.encode_utf16().collect();
                if let Some(m) = exported.exec(&line) {
                    let name = m.group(&line, 1).unwrap();
                    classes.push((String::from_utf16_lossy(name), owner.clone()));
                }
            }
        }
    }
    assert!(!classes.is_empty());
    let sends_to = |card: &str, owner: &str| {
        real_map().nodes.iter().any(|(n, c)| {
            n == card
                && strings(c, "skip_when")
                    .iter()
                    .any(|s| sb_js::trim_end(s).ends_with(&format!("→ {owner}")))
        })
    };
    let mut missed = Vec::new();
    for (symbol, owner) in &classes {
        let top: Vec<String> = real(symbol).into_iter().take(3).collect();
        if !top.contains(owner) && !top.iter().any(|n| sends_to(n, owner)) {
            missed.push(format!("{symbol} ({owner}): {}", top.join(", ")));
        }
    }
    assert!(
        missed.is_empty(),
        "{} of {}:\n{}",
        missed.len(),
        classes.len(),
        missed.join("\n")
    );
}

#[test]
fn routes_c_sharp_the_language_this_product_writes_though_it_is_one_letter_and_a_sign() {
    assert_eq!(real("C#").first().map(String::as_str), Some("codeintel"));
}

#[test]
fn routes_every_mixed_case_word_a_card_writes_when_it_is_asked_lower_cased_to_a_card_that_writes_it()
 {
    let mut word_re = sb_js::jsre::fixed(r"[A-Za-z0-9]*[a-z][A-Za-z0-9]*", "");
    let mut asked = BTreeSet::new();
    for (name, card) in &real_map().nodes {
        let mut routed = Vec::new();
        for key in ["purpose", "read_when", "entrypoints", "centers"] {
            match field(card, key) {
                Some(Value::String(s)) => routed.push(s.to_string_lossy()),
                Some(Value::Array(_)) => routed.extend(strings(card, key)),
                Some(v @ Value::Object(_)) => routed.push(sb_js::json::stringify(v).unwrap()),
                _ => {}
            }
        }
        let text: Vec<u16> = routed.join(" ").encode_utf16().collect();
        let mut at = 0;
        while at < text.len() {
            word_re.last_index = 0;
            let rest = text.get(at..).unwrap();
            let Some(m) = word_re.exec(rest) else { break };
            let word = String::from_utf16_lossy(m.group(rest, 0).unwrap());
            at += m.index + m.group(rest, 0).map_or(1, <[u16]>::len).max(1);
            if !word.chars().skip(1).any(|c| c.is_ascii_uppercase()) {
                continue;
            }
            let names = real(&word.to_ascii_lowercase());
            assert!(
                names.contains(name),
                "{} ({name})",
                word.to_ascii_lowercase()
            );
            asked.insert(word);
        }
    }
    assert!(asked.contains("SQLite"), "{asked:?}");
    assert!(real("sqlite").contains(&"memory".to_owned()));
}

#[test]
fn routes_an_ies_or_es_plural_to_the_cards_of_its_singular_and_the_plural_of_a_word_ending_in_e_too()
 {
    assert_eq!(real("memories").first().map(String::as_str), Some("memory"));
    for (plural, singular) in [
        ("memories", "memory"),
        ("processes", "process"),
        ("policies", "policy"),
        ("caches", "cache"),
        ("leases", "lease"),
        ("phases", "phase"),
    ] {
        assert!(!real(singular).is_empty(), "{singular}");
        assert_eq!(sorted(real(plural)), sorted(real(singular)), "{plural}");
    }
}

// ---- a checkout of four crates ----

const MODULES: [&str; 4] = ["alpha", "beta", "delta", "gamma"];
const EXACT: [(&str, &[&str]); 4] = [
    ("alpha", &["beta"]),
    ("beta", &["gamma"]),
    ("delta", &["beta", "gamma"]),
    ("gamma", &["delta"]),
];

fn manifest(name: &str, rest: &str) -> String {
    format!("[package]\nname = \"sb-{name}\"\n\n{rest}")
}

fn files() -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = MODULES
        .iter()
        .map(|m| (format!("rust/crates/sb-{m}/src/lib.rs"), String::new()))
        .collect();
    let manifests = [
        (
            "alpha",
            "[dependencies]\nsb-beta.workspace = true\n# sb-gamma.workspace = true\nserde = \"1\"\nsb-alpha = { path = \".\" }\n\n[dev-dependencies]\nsb-gamma.workspace = true\n",
        ),
        (
            "beta",
            "[dependencies]\nsb-gamma = { path = \"../sb-gamma\" } # sb-alpha\n",
        ),
        (
            "gamma",
            "[target.'cfg(unix)'.dependencies]\nsb-delta.workspace = true\n",
        ),
        (
            "delta",
            "[build-dependencies]\nsb-gamma.workspace = true\n\n[dependencies]\nsb-beta.workspace = true\nsb-gone.workspace = true\n",
        ),
    ];
    for (name, rest) in manifests {
        files.push((
            format!("rust/crates/sb-{name}/Cargo.toml"),
            manifest(name, rest),
        ));
    }
    files.push(("docs/contracts/some-rule.md".into(), "# some rule\n".into()));
    files
}

struct Fixture {
    world: World,
    scan: Scan,
}

impl Fixture {
    fn new() -> Fixture {
        let world = World::new();
        for (rel, text) in files() {
            world.write(&rel, &text);
        }
        let scan = scan_crates(&world.root).unwrap();
        Fixture { world, scan }
    }

    fn root(&self) -> &PathBuf {
        &self.world.root
    }

    fn check(&self, text: &str) -> Vec<String> {
        self.check_with(&LAYOUT, text)
    }

    fn check_with(&self, layout: &Layout, text: &str) -> Vec<String> {
        let map = parse_map(layout, text);
        let mut problems = map.problems;
        problems.extend(check_map(layout, &map.nodes, &self.scan, self.root()));
        problems
    }

    fn write_map(&self, text: &str) {
        self.world.write(LAYOUT.map_path, text);
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let root = self.root().to_str().unwrap().to_owned();
        let mut all = vec!["repo-map", "--root", &root];
        all.extend(args);
        let Said {
            status,
            stdout,
            stderr,
        } = self.world.run(&all);
        (status, format!("{stdout}{stderr}"))
    }
}

fn flow(list: &[&str]) -> String {
    let quoted: Vec<String> = list.iter().map(|s| format!("\"{s}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

/// A card of the fixture; an override with an empty value drops the field.
fn card(name: &str, over: &[(&str, &str)]) -> String {
    let file = if MODULES.contains(&name) {
        format!("rust/crates/sb-{name}/src/lib.rs")
    } else {
        String::new()
    };
    let deps = EXACT
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(&[][..], |(_, d)| d);
    let mut fields: Vec<(String, String)> = [
        ("purpose", format!("\"The {name} module.\"")),
        ("entrypoints", flow(&[&file])),
        ("depends_on", flow(deps)),
        ("contracts", flow(&["some-rule"])),
        (
            "read_when",
            format!("\n      - \"working on {name} things\""),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    for (key, value) in over {
        match fields.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = (*value).to_owned(),
            None => fields.push(((*key).to_owned(), (*value).to_owned())),
        }
    }
    let mut out = vec![format!("  {name}:")];
    for (k, v) in fields.iter().filter(|(_, v)| !v.is_empty()) {
        let space = if v.starts_with('\n') { "" } else { " " };
        out.push(format!("    {k}:{space}{v}"));
    }
    out.join("\n")
}

fn map_of(cards: &[String]) -> String {
    format!("# fixture\nversion: 1\n\nnodes:\n{}\n", cards.join("\n\n"))
}

fn exact_map() -> String {
    map_of(&MODULES.map(|n| card(n, &[])))
}

/// The map with these overrides of some cards.
fn map_with(over: &[(&str, &[(&str, &str)])]) -> String {
    map_of(&MODULES.map(|n| {
        card(
            n,
            over.iter()
                .find(|(m, _)| *m == n)
                .map_or(&[][..], |(_, o)| o),
        )
    }))
}

fn nodes(text: &str) -> Vec<(String, Card)> {
    parse_map(&LAYOUT, text).nodes
}

fn names(nodes: &[(String, Card)], query: &str) -> Vec<String> {
    names_of(route(&LAYOUT, nodes, &[query]))
}

fn reading(name: &str, line: &str) -> String {
    card(name, &[("read_when", &format!("\n      - \"{line}\""))])
}

fn terms(words: &[&str]) -> Vec<String> {
    terms_of(&LAYOUT, words)
}

#[test]
fn derives_edges_from_runtime_and_build_dependencies_and_nothing_else() {
    // Not edges: the commented line, the dev-dependency, the foreign crate, the crate itself and a
    // crate that is not there.
    let f = Fixture::new();
    assert_eq!(f.scan.modules, MODULES);
    for (module, deps) in EXACT {
        let mut to: Vec<&str> = f.scan.edges[module]
            .iter()
            .map(|(m, _)| m.as_str())
            .collect();
        to.sort_unstable();
        assert_eq!(to, deps, "{module}");
    }
    assert_eq!(
        f.scan.edges["alpha"][0].1,
        "rust/crates/sb-alpha/Cargo.toml depends on \"sb-beta\""
    );
}

#[test]
fn derives_edges_from_every_way_a_manifest_names_a_crate() {
    let f = Fixture::new();
    f.world.write(
        "rust/crates/sb-alpha/Cargo.toml",
        "[package]\nname = \"sb-alpha\"\n\n[dependencies.sb-beta] # a table of its own\npath = \"../sb-beta\"\n\n\
         [dev-dependencies.sb-gone]\npath = \"../sb-gone\"\n\n[dependencies]\nother = { package = \"sb-gamma\", path = \"../sb-gamma\" }\n\
         \"sb-delta\" = { path = \"../sb-delta\" }\n",
    );
    f.world.write(
        "rust/crates/sb-beta/Cargo.toml",
        "[dev-dependencies.sb-alpha]\npath = \"../sb-alpha\"\n\n[features]\nsb-delta = []\n# x = { package = \"sb-delta\" }\n",
    );
    let scan = scan_crates(f.root()).unwrap();
    let to = |module: &str| -> Vec<String> {
        scan.edges[module].iter().map(|(m, _)| m.clone()).collect()
    };
    assert_eq!(to("alpha"), ["beta", "gamma", "delta"]);
    assert_eq!(to("beta"), Vec::<String>::new());
}

#[test]
fn accepts_a_map_whose_cards_match_the_code() {
    assert_eq!(Fixture::new().check(&exact_map()), Vec::<String>::new());
}

#[test]
fn reports_an_import_the_card_omits_with_the_file_that_makes_it() {
    let f = Fixture::new();
    assert_eq!(
        f.check(&map_with(&[("alpha", &[("depends_on", "[]")])])),
        [format!(
            "card \"alpha\": imports beta but depends_on omits it (rust/crates/sb-alpha/Cargo.toml depends on \"sb-beta\") — {FIX}"
        )]
    );
}

#[test]
fn reports_an_edge_the_code_no_longer_has() {
    let f = Fixture::new();
    assert_eq!(
        f.check(&map_with(&[(
            "alpha",
            &[("depends_on", &flow(&["beta", "delta"]))]
        )])),
        [format!(
            "card \"alpha\": depends_on lists delta, which it no longer imports — {FIX}"
        )]
    );
}

#[test]
fn reports_a_module_without_a_card_and_a_card_without_a_module() {
    let f = Fixture::new();
    let problems = f.check(&map_of(&[
        card("alpha", &[]),
        card("beta", &[]),
        card("gamma", &[]),
        card("omega", &[("entrypoints", "[]")]),
    ]));
    for want in [
        format!(
            "rust/crates/sb-delta/ has no card — {FIX}, then fill in its purpose, entrypoints and read_when"
        ),
        "card \"omega\": rust/crates/sb-omega/ does not exist — remove the card or rename it"
            .to_owned(),
    ] {
        assert!(problems.contains(&want), "{want}: {problems:?}");
    }
}

#[test]
fn reports_cards_whose_fields_point_at_nothing() {
    let f = Fixture::new();
    let gone = flow(&["rust/crates/sb-alpha/src/gone.rs"]);
    let outside = flow(&["rust/crates/sb-gamma/src/lib.rs"]);
    let problems = f.check(&map_of(&[
        card(
            "alpha",
            &[
                ("entrypoints", &gone),
                ("contracts", &flow(&["no-such-rule"])),
            ],
        ),
        card(
            "beta",
            &[
                ("entrypoints", &outside),
                ("skip_when", "\n      - \"elsewhere → nowhere\""),
            ],
        ),
        card("delta", &[("read_when", "[]"), ("owner", "\"someone\"")]),
        card(
            "gamma",
            &[
                ("purpose", ""),
                ("skip_when", "\n      - \"no arrow here\""),
            ],
        ),
    ]));
    for want in [
        "card \"alpha\": entrypoint rust/crates/sb-alpha/src/gone.rs does not exist",
        "card \"alpha\": contract \"no-such-rule\" is not a file in docs/contracts/",
        "card \"beta\": entrypoint rust/crates/sb-gamma/src/lib.rs is not inside rust/crates/sb-beta/",
        "card \"beta\": skip_when sends to \"nowhere\", which has no module",
        "card \"delta\": \"read_when\" needs at least one line",
        "card \"gamma\": \"purpose\" is missing",
        "card \"gamma\": skip_when line must end with \"→ <card>\": \"no arrow here\"",
    ] {
        assert!(problems.iter().any(|p| p == want), "{want}: {problems:?}");
    }
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with("card \"delta\": unknown field \"owner\""))
    );
}

#[test]
fn reports_a_line_it_cannot_read_instead_of_skipping_it() {
    let f = Fixture::new();
    let text = exact_map().replace(
        "    purpose: \"The beta module.\"",
        "    purpose: The beta module.",
    );
    assert_eq!(
        f.check(&text),
        [
            format!(
                "{}:14: value is not JSON: The beta module.",
                LAYOUT.map_path
            ),
            "card \"beta\": \"purpose\" must be one non-empty sentence".to_owned(),
        ]
    );
}

#[test]
fn write_sets_every_depends_on_from_the_imports_adds_a_card_per_new_module_and_changes_nothing_else()
 {
    let f = Fixture::new();
    let stale = map_of(&[
        card("alpha", &[("depends_on", &flow(&["delta"]))]),
        card("beta", &[("depends_on", "")]),
        card("gamma", &[]),
    ]);
    let written = write_depends_on(&LAYOUT, &stale, &f.scan);
    assert_eq!(write_depends_on(&LAYOUT, &written, &f.scan), written);
    let cards = nodes(&written);
    assert_eq!(
        cards.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        MODULES
    );
    for ((name, card), (_, deps)) in cards.iter().zip(EXACT) {
        assert_eq!(strings(card, "depends_on"), deps, "{name}");
    }
    assert_eq!(
        f.check(&written),
        [
            "card \"delta\": \"purpose\" must be one non-empty sentence",
            "card \"delta\": \"read_when\" needs at least one line",
            "card \"delta\": \"entrypoints\" lists 1 to 4 files",
        ]
    );
    let kept = |l: &&str| !l.is_empty() && !l.contains("depends_on");
    let mut skeleton = sb_js::jsre::fixed(
        r#"^ {2}delta:$|^ {4}(?:purpose|entrypoints|contracts|read_when): (?:""|\[\])$"#,
        "",
    );
    let before: Vec<&str> = stale.split('\n').filter(kept).collect();
    let after: Vec<&str> = written
        .split('\n')
        .filter(|l| kept(l) && !skeleton.test(&l.encode_utf16().collect::<Vec<u16>>()))
        .collect();
    assert_eq!(before, after);
}

#[test]
fn route_ranks_the_cards_a_task_s_words_match_the_name_first() {
    let map = nodes(&exact_map());
    assert_eq!(names(&map, "gamma"), ["gamma"]);
    assert_eq!(route(&LAYOUT, &map, &["module", "beta"])[0].name, "beta");
    assert!(names(&map, "xyzzy").is_empty());
}

#[test]
fn reads_a_quoted_phrase_as_its_words_on_the_command_line_too() {
    let f = Fixture::new();
    let map = nodes(&exact_map());
    assert_eq!(
        route(&LAYOUT, &map, &["module gamma"]),
        route(&LAYOUT, &map, &["module", "gamma"])
    );
    assert_eq!(names(&map, "module gamma")[0], "gamma");
    f.write_map(&exact_map());
    let (status, out) = f.run(&["--route", "module gamma"]);
    assert!(out.contains("## gamma — The gamma module."), "{out}");
    assert_eq!(status, 0);
}

#[test]
fn drops_filler_words_so_a_sentence_whose_meaningful_words_match_no_card_is_a_miss_on_the_command_line_too()
 {
    let f = Fixture::new();
    let map = nodes(&exact_map());
    assert!(names(&map, "the xyzzy is on a").is_empty());
    assert!(names(&map, "a").is_empty());
    f.write_map(&exact_map());
    let (status, out) = f.run(&["--route", "the xyzzy is on a"]);
    assert!(
        out.contains("no card matches \"the xyzzy is on a\""),
        "{out}"
    );
    assert_eq!(status, 1);
}

#[test]
fn tells_a_query_with_no_meaningful_word_from_a_miss_and_never_asks_to_fix_the_map_for_it() {
    let f = Fixture::new();
    assert!(terms(&["fix the bug"]).is_empty());
    assert!(terms(&[]).is_empty());
    f.write_map(&exact_map());
    for query in [&["fix the bug"][..], &["the", "a"], &[]] {
        let mut args = vec!["--route"];
        args.extend(query);
        let (status, out) = f.run(&args);
        assert!(
            out.contains("no meaningful word in the query"),
            "{query:?}: {out}"
        );
        assert!(!out.contains("read_when"), "{query:?}: {out}");
        assert_eq!(status, 2, "{query:?}");
    }
}

#[test]
fn drops_the_clitic_of_a_possessive_or_a_negation_so_its_letter_matches_no_card_that_has_one() {
    assert_eq!(terms(&["the agent's lease"]), ["agent", "lease"]);
    assert_eq!(terms(&["it’s the agent’s"]), ["agent"]);
    assert_eq!(
        terms(&["don't touch the lease, it isn't held"]),
        ["touch", "lease", "held"]
    );
    assert_eq!(
        terms(&["Don't touch the Agent'S lease"]),
        ["touch", "agent", "lease"]
    );
    let map = nodes(&map_of(&[
        reading("alpha", "the worker's queue"),
        card("beta", &[]),
        card("delta", &[]),
        card("gamma", &[]),
    ]));
    assert_eq!(names(&map, "beta's"), ["beta"]);
}

#[test]
fn keeps_c_sharp_and_f_sharp_as_one_word_each_so_the_language_routes_while_the_letter_alone_does_not()
 {
    assert_eq!(terms(&["C# parser"]), ["csharp", "parser"]);
    let map = nodes(&map_of(&[
        reading("alpha", "scripts in F#"),
        reading("beta", "Unity and C#: C# parsing"),
        card("delta", &[]),
        card("gamma", &[]),
    ]));
    assert_eq!(names(&map, "C#"), ["beta"]);
    assert_eq!(names(&map, "f#"), ["alpha"]);
    assert!(names(&map, "c").is_empty());
}

#[test]
fn splits_a_symbol_into_the_words_its_file_and_the_cards_spell_on_both_sides() {
    assert_eq!(
        terms(&["CampaignManager"]),
        ["campaign", "manager", "campaignmanager"]
    );
    assert_eq!(
        terms(&["AgentDBAdapter"]),
        ["agent", "db", "adapter", "agentdbadapter"]
    );
    assert_eq!(
        terms(&["HNSWVectorStore"]),
        ["hnsw", "vector", "store", "hnswvectorstore"]
    );
    let keeper = flow(&["rust/crates/sb-alpha/src/lease-keeper.rs"]);
    let map = nodes(&map_of(&[
        card("alpha", &[("entrypoints", &keeper)]),
        reading("beta", "the HNSWVectorStore index"),
        card("delta", &[]),
        card("gamma", &[]),
    ]));
    assert_eq!(names(&map, "LeaseKeeper"), ["alpha"]);
    assert_eq!(names(&map, "vector store"), ["beta"]);
}

#[test]
fn keeps_a_symbol_whole_beside_its_words_so_a_card_that_writes_sqlite_is_found_by_sqlite() {
    let map = nodes(&map_of(&[
        reading("alpha", "the SQLite store"),
        reading("beta", "a typedeventbus listener"),
        card("delta", &[]),
        card("gamma", &[]),
    ]));
    assert_eq!(names(&map, "sqlite"), ["alpha"]);
    assert_eq!(names(&map, "SQLite"), ["alpha"]);
    assert_eq!(names(&map, "TypedEventBus"), ["beta"]);
}

#[test]
fn matches_whole_words_a_plural_and_from_five_letters_the_start_of_a_longer_word_never_a_piece_of_one()
 {
    let map = nodes(&map_of(&[
        card("alpha", &[]),
        card("beta", &[]),
        card("delta", &[]),
        reading("gamma", "configuration and autonomy"),
    ]));
    assert!(names(&map, "amm").is_empty());
    assert!(names(&map, "orking").is_empty());
    assert_eq!(names(&map, "modules"), MODULES);
    assert_eq!(names(&map, "config"), ["gamma"]);
    assert!(names(&map, "auto").is_empty());
}

#[test]
fn folds_a_plural_onto_its_singular_however_english_spells_it_and_leaves_a_word_that_ends_in_s_whole()
 {
    let map = nodes(&map_of(&[
        reading("alpha", "memory policy process"),
        reading("beta", "cache lease size"),
        reading("delta", "status analysis"),
        card("gamma", &[]),
    ]));
    for q in ["memories", "policies", "processes"] {
        assert_eq!(names(&map, q), ["alpha"], "{q}");
    }
    for q in ["caches", "leases", "sizes"] {
        assert_eq!(names(&map, q), ["beta"], "{q}");
    }
    for q in ["status", "statuses", "analysis"] {
        assert_eq!(names(&map, q), ["delta"], "{q}");
    }
    for q in [
        "memory", "policy", "process", "cache", "lease", "size", "status",
    ] {
        assert!(!names(&map, q).is_empty(), "{q}");
    }
    for w in ["status", "process", "analysis", "bus"] {
        assert_eq!(singulars(w), [w]);
    }
    for (plural, singular) in [
        ("memories", "memory"),
        ("processes", "process"),
        ("caches", "cache"),
    ] {
        assert!(singulars(plural).iter().any(|s| s == singular), "{plural}");
    }
}

#[test]
fn routes_a_plural_and_its_singular_to_the_same_cards_when_one_card_writes_each() {
    let map = nodes(&map_of(&[
        reading("alpha", "task leases"),
        reading("beta", "the lease of a worktree"),
        reading("delta", "memories and processes"),
        reading("gamma", "memory of a process"),
    ]));
    for (plural, singular, both) in [
        ("leases", "lease", ["alpha", "beta"]),
        ("memories", "memory", ["delta", "gamma"]),
        ("processes", "process", ["delta", "gamma"]),
    ] {
        assert_eq!(sorted(names(&map, plural)), both, "{plural}");
        assert_eq!(sorted(names(&map, singular)), both, "{singular}");
    }
    assert_eq!(names(&map, "leases"), ["alpha", "beta"]);
    assert_eq!(names(&map, "lease"), ["beta", "alpha"]);
}

#[test]
fn puts_the_card_a_query_names_in_full_before_a_card_whose_name_it_only_shares_a_word_with() {
    let map = nodes(&map_of(&[card("agent-core", &[]), card("core", &[])]));
    assert_eq!(names(&map, "core"), ["core", "agent-core"]);
    assert_eq!(names(&map, "agent core"), ["agent-core", "core"]);
    assert_eq!(names(&map, "agent-core"), ["agent-core", "core"]);
}

const GAMMA_DEPS: &str = "    depends_on: [\"delta\"]";
const BETA_DEPS: &str = "    depends_on: [\"gamma\"]";

#[test]
fn reports_a_value_on_the_key_s_line_with_items_below_it_instead_of_merging_the_two() {
    let text = exact_map().replace(BETA_DEPS, &format!("{BETA_DEPS}\n      - \"alpha\""));
    let line = text
        .split('\n')
        .position(|l| l == "      - \"alpha\"")
        .unwrap()
        + 1;
    let map = parse_map(&LAYOUT, &text);
    assert_eq!(strings(&map.nodes[1].1, "depends_on"), ["gamma"]);
    assert_eq!(
        map.problems,
        [format!(
            "{}:{line}: \"depends_on\" has a value on its line and items below it — keep one form (cargo xtask repo-map --write rewrites it)",
            LAYOUT.map_path
        )]
    );
}

#[test]
fn reports_a_field_a_card_sets_twice() {
    let f = Fixture::new();
    let problems = f.check(&exact_map().replace(BETA_DEPS, &format!("{BETA_DEPS}\n{BETA_DEPS}")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].ends_with(": card \"beta\" sets \"depends_on\" twice"),
        "{problems:?}"
    );
}

#[test]
fn reports_an_entry_a_list_holds_twice() {
    let f = Fixture::new();
    assert_eq!(
        f.check(&exact_map().replace(BETA_DEPS, "    depends_on: [\"gamma\", \"gamma\"]")),
        ["card \"beta\": \"depends_on\" lists \"gamma\" twice"]
    );
}

#[test]
fn write_replaces_a_depends_on_together_with_the_items_below_it_so_the_fix_it_names_works() {
    let f = Fixture::new();
    let blocky = exact_map()
        .replace(
            "    depends_on: [\"beta\"]",
            "    depends_on:\n      - \"delta\"\n      - \"gamma\"\n      - \"beta\"",
        )
        .replace(BETA_DEPS, &format!("{BETA_DEPS}\n      - \"alpha\""));
    assert!(blocky.contains(GAMMA_DEPS));
    let problems = f.check(&blocky);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("\"depends_on\" has a value on its line and items below it")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with("card \"alpha\": depends_on lists delta")),
        "{problems:?}"
    );
    let written = write_depends_on(&LAYOUT, &blocky, &f.scan);
    assert_eq!(written, exact_map());
    assert!(f.check(&written).is_empty());
}

// ---- violations: an edge from a foundation module to a module outside it ----

/// beta and gamma play the foundation: beta -> gamma stays inside it, gamma -> delta leaves it.
fn small_foundation() -> Layout {
    let mut layout = Layout::rust();
    layout.foundation = &["beta", "gamma"];
    layout
}

fn violations(entries: &str) -> String {
    format!("\n      {entries}")
}

#[test]
fn is_demanded_for_each_such_edge_and_for_no_other() {
    let f = Fixture::new();
    assert_eq!(
        f.check_with(&small_foundation(), &exact_map()),
        [
            "card \"gamma\": imports delta (rust/crates/sb-gamma/Cargo.toml depends on \"sb-delta\"), but gamma is a foundation module (beta, gamma) and delta is not — record it under \"violations\" as delta: \"<why> Follow-up: #<ticket>\", or remove the import"
        ]
    );
}

#[test]
fn is_accepted_once_recorded_with_its_follow_up_ticket() {
    let f = Fixture::new();
    let recorded = violations("delta: \"gamma loads delta. Follow-up: #7.\"");
    let map = map_with(&[("gamma", &[("violations", &recorded)])]);
    assert_eq!(
        f.check_with(&small_foundation(), &map),
        Vec::<String>::new()
    );
}

#[test]
fn needs_a_ticket_and_cannot_be_recorded_where_the_rule_does_not_apply() {
    let f = Fixture::new();
    let alpha = violations("beta: \"Follow-up: #7.\"");
    let beta = violations("gamma: \"Follow-up: #7.\"");
    let gamma =
        violations("delta: \"someone should fix this\"") + &violations("alpha: \"Follow-up: #7.\"");
    let map = map_with(&[
        ("alpha", &[("violations", &alpha)]),
        ("beta", &[("violations", &beta)]),
        ("delta", &[("violations", "[\"beta\"]")]),
        ("gamma", &[("violations", &gamma)]),
    ]);
    assert_eq!(
        f.check_with(&small_foundation(), &map),
        [
            "card \"alpha\": violations lists beta, but only a foundation module's edges are violations (beta, gamma) — use \"note\"",
            "card \"beta\": violations lists gamma, which is a foundation module — remove the entry",
            "card \"delta\": \"violations\" maps the module an edge reaches to why it is wrong and its follow-up ticket",
            "card \"gamma\": the delta violation must name its follow-up ticket as #<id>",
            "card \"gamma\": violations lists alpha, which it no longer imports — remove the entry",
        ]
    );
}

#[test]
fn write_starts_a_map_its_own_parser_reads_where_there_is_none_or_none_with_a_nodes_key() {
    let f = Fixture::new();
    for text in [
        "",
        "# a map still to write\n",
        "# no nodes key\nversion: 1\n",
    ] {
        let written = write_depends_on(&LAYOUT, text, &f.scan);
        let map = parse_map(&LAYOUT, &written);
        assert!(map.problems.is_empty(), "{text:?}: {:?}", map.problems);
        assert_eq!(
            map.nodes
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            MODULES,
            "{text:?}"
        );
        assert_eq!(
            written.lines().filter(|l| *l == "version: 1").count(),
            1,
            "{text:?}"
        );
        assert_eq!(
            write_depends_on(&LAYOUT, &written, &f.scan),
            written,
            "{text:?}"
        );
    }
    // A checkout with no map yet.
    assert!(!f.root().join(LAYOUT.map_path).exists());
    assert_eq!(f.run(&["--write"]).0, 0);
    let (status, out) = f.run(&[]);
    assert!(!out.contains("unreadable line"), "{out}");
    assert!(
        out.contains("card \"alpha\": \"read_when\" needs at least one line"),
        "{out}"
    );
    assert_eq!(status, 1);
}

#[test]
fn the_command_line_exits_1_on_drift_0_when_clean_and_routes() {
    let f = Fixture::new();
    f.write_map(&map_with(&[("alpha", &[("depends_on", "[]")])]));
    let (status, out) = f.run(&[]);
    assert_eq!(status, 1, "{out}");
    assert!(
        out.contains("card \"alpha\": imports beta but depends_on omits it"),
        "{out}"
    );

    assert_eq!(f.run(&["--write"]).0, 0);
    let (status, out) = f.run(&[]);
    assert!(
        out.contains("repo-map: clean — 4 modules, 5 import edges"),
        "{out}"
    );
    assert_eq!(status, 0);

    let (status, out) = f.run(&["--route", "gamma"]);
    assert_eq!(status, 0);
    assert!(out.contains("## gamma — The gamma module."), "{out}");
    assert!(out.contains("1 hop:      delta"), "{out}");
    assert_eq!(f.run(&["--route", "xyzzy"]).0, 1);
}

/// Left by the gates' port while the doctor was not ported: started through a link, it still runs.
#[cfg(unix)]
#[test]
fn the_command_runs_when_started_by_a_symlinked_path() {
    let f = Fixture::new();
    f.write_map(&exact_map());
    let link = f.root().join("linked-xtask");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_xtask"), &link).unwrap();
    let out = std::process::Command::new(link)
        .args(["repo-map", "--root"])
        .arg(f.root())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("repo-map: clean — 4 modules"));
}
