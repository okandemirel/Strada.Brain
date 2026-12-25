//! `src/agents/autonomy/spec-scope.test.ts`

use std::fs;

use sb_replay::TempDir;
use sb_verify::agents::autonomy::spec_scope::{
    ScheduledElement, SpecCoverageReport, assess_spec_scope, element_code_tokens,
    extract_flattened_schedule, extract_scheduled_elements, find_design_doc,
    schedule_looks_present, strip_cs_comments,
};

const GDD_SNIPPET: &str = "
## Cave features

| Stage | Feature | Effect |
|-------|---------|--------|
| Cave 23 | Gas Vent | Pushes the drone upward |
| Cave 31 | Echo-Shaft | Drops the drone to the next chamber |
| Cave 38 | Crystal Seam | Reveals the map nearby |
| Cave 44 | Glow Moss | Lights a radius around the drone |
| Cave 53 | Rockfall | Closes a passage after a delay |
";
const SNIPPET_NAMES: [&str; 5] = [
    "Gas Vent",
    "Echo-Shaft",
    "Crystal Seam",
    "Glow Moss",
    "Rockfall",
];

fn extract(doc: &str) -> Vec<ScheduledElement> {
    extract_scheduled_elements(doc, None).expect("extract")
}

fn extract_names(doc: &str) -> Vec<String> {
    extract(doc).into_iter().map(|e| e.name).collect()
}

fn els(pairs: &[(&str, &str)]) -> Vec<ScheduledElement> {
    pairs
        .iter()
        .map(|(unlock, name)| ScheduledElement {
            unlock: (*unlock).to_owned(),
            name: (*name).to_owned(),
        })
        .collect()
}

fn present(doc: &str) -> bool {
    schedule_looks_present(doc).expect("present")
}

fn tokens(name: &str) -> Vec<String> {
    element_code_tokens(name).expect("tokens")
}

fn strip(code: &str) -> String {
    let units: Vec<u16> = code.encode_utf16().collect();
    strip_cs_comments(&units, false)
        .expect("strip")
        .to_string_lossy()
}

fn assess(root: &TempDir) -> SpecCoverageReport {
    assess_spec_scope(&root.path(), None, None, None).expect("assess")
}

fn missing(report: &SpecCoverageReport) -> Vec<&str> {
    report.missing.iter().map(|m| m.name.as_str()).collect()
}

fn tmp() -> TempDir {
    TempDir::new().expect("tmp")
}

fn mkdir(path: &str) {
    fs::create_dir_all(path).expect("mkdir");
}

fn write(path: &str, body: &str) {
    fs::write(path, body).expect("write");
}

#[test]
fn word_prefixed_ids_staffing_tables_and_strings_in_comment_stripping() {
    let gdd = [
        "| Stage | Feature | Notes |",
        "| --- | --- | --- |",
        "| Cave 51 | Gas Vent | lifts |",
        "| Depth 58 | Glow Moss | lights |",
    ]
    .join("\n");
    assert_eq!(extract_names(&gdd), ["Gas Vent", "Glow Moss"]);
    let staffing = [
        "| # | Who | Role |",
        "| --- | --- | --- |",
        "| 1 | Alice (producer) | plans |",
    ]
    .join("\n");
    assert_eq!(extract(&staffing), []);
    assert!(strip(r#"class C { string separator="//"; void GasVent() {} }"#).contains("GasVent"));
    assert!(!strip("void M() { retry:// TODO GasVent\n }").contains("GasVent"));
}

#[test]
fn an_arrival_id_in_any_shape_and_a_comment_is_not_an_implementation() {
    let gdd = [
        "| Stage | Feature | Notes |",
        "| --- | --- | --- |",
        "| 47 | Teleporter | bends the path |",
        "| Ch33 | Magnet | pulls items |",
        "| Rm37-39 | Springboard | launches |",
    ]
    .join("\n");
    assert_eq!(extract_names(&gdd), ["Teleporter", "Magnet", "Springboard"]);
    assert!(
        !strip("// TODO Teleporter Magnet\nclass A { /* Springboard */ int x; }")
            .contains("Teleporter")
    );
    assert!(strip("class Teleporter { }").contains("Teleporter"));
}

#[test]
fn extracts_the_schedule_from_a_gdd_style_table() {
    let found = extract(GDD_SNIPPET);
    let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, SNIPPET_NAMES);
    assert_eq!(found.first().map(|e| e.unlock.as_str()), Some("Cave 23"));
}

#[test]
fn builds_code_token_shapes_an_implementation_might_use() {
    assert!(tokens("Crystal Seam").iter().any(|t| t == "CrystalSeam"));
    assert!(tokens("Echo-Shaft").iter().any(|t| t == "EchoShaft"));
}

#[test]
fn names_scheduled_elements_missing_from_assets_code() {
    let root = tmp();
    mkdir(&root.join("docs"));
    write(
        &root.join("docs/GDD.md"),
        &format!(
            "{GDD_SNIPPET}\n# rest of a large document\n{}",
            "x".repeat(500)
        ),
    );
    let scripts = root.join("Assets/Modules/M/Scripts");
    mkdir(&scripts);
    write(
        &format!("{scripts}/CrystalSeam.cs"),
        "public class CrystalSeam {}",
    );

    let report = assess(&root);
    assert_eq!(report.scheduled, 5);
    assert_eq!(
        missing(&report),
        ["Gas Vent", "Echo-Shaft", "Glow Moss", "Rockfall"]
    );
}

#[test]
fn finds_the_largest_markdown_under_docs() {
    let root = tmp();
    mkdir(&root.join("docs/design"));
    write(&root.join("docs/readme.md"), "# Notes");
    write(
        &root.join("docs/design/survey-notes.md"),
        "# Survey notes\n\nFeature list: vents, seams, and the drone's battery",
    );
    let expected: std::path::PathBuf = [root.path().as_str(), "docs", "design", "survey-notes.md"]
        .iter()
        .collect();
    assert_eq!(
        find_design_doc(&root.path()).expect("find"),
        Some(expected.to_string_lossy().into_owned())
    );
}

#[test]
fn finds_a_short_element_name_as_an_identifier_only() {
    let root = tmp();
    mkdir(&root.join("docs"));
    mkdir(&root.join("Assets"));
    write(
        &root.join("docs/GDD.md"),
        "| Cave 1 | Moss |\n| Cave 2 | Vent |\n| Cave 3 | Seam |\n",
    );
    write(
        &root.join("Assets/A.cs"),
        "public class Moss {} // eventually\nclass Seam {}\n",
    );
    let report = assess_spec_scope(&root.path(), Some(&root.join("docs/GDD.md")), None, None)
        .expect("assess");
    assert_eq!(report.scheduled, 3);
    assert_eq!(missing(&report), ["Vent"]);
}

fn flattened() -> String {
    [
        "Cave features",
        "Stage",
        "Feature",
        "Effect",
        "Cave 23",
        "Gas Vent",
        "Pushes the drone upward",
        "Cave 38",
        "Crystal Seam",
        "Reveals the map nearby",
        "Cave 44",
        "Glow Moss",
        "Lights a radius around the drone",
        "Cave 53",
        "Rockfall",
        "Closes a passage after a delay",
        "",
        "Drone upgrades",
        "The battery grows after every completed survey.",
    ]
    .join("\n")
}

#[test]
fn reads_the_rows_a_converter_flattened() {
    assert_eq!(
        extract(&flattened()),
        els(&[
            ("Cave 23", "Gas Vent"),
            ("Cave 38", "Crystal Seam"),
            ("Cave 44", "Glow Moss"),
            ("Cave 53", "Rockfall"),
        ])
    );
}

#[test]
fn stops_at_the_end_of_the_table_and_does_not_invent_elements_from_prose() {
    let after = format!(
        "{}\nCave 97\nnot a table row at all — this is a sentence about Cave 97.",
        flattened()
    );
    assert_eq!(
        extract_names(&after),
        ["Gas Vent", "Crystal Seam", "Glow Moss", "Rockfall"]
    );
    assert_eq!(extract("# GDD\n\nA cave-mapping game with 37 caves."), []);
    let staffing = [
        "Stage",
        "Feature",
        "Owner",
        "Cave 1",
        "Ada Lovelace (designer)",
        "art",
    ]
    .join("\n");
    assert_eq!(extract(&staffing), []);
}

#[test]
fn still_reads_an_ordinary_pipe_table() {
    assert_eq!(extract_names(GDD_SNIPPET), SNIPPET_NAMES);
}

#[test]
fn offers_the_name_without_its_notes_as_well_as_with_them() {
    let lit = tokens("Glow Moss (lit)");
    for expected in ["GlowMossLit", "GlowMoss", "glowmoss"] {
        assert!(lit.iter().any(|t| t == expected), "{expected}: {lit:?}");
    }
    assert_eq!(tokens("Crystal Seam"), ["CrystalSeam", "crystalseam"]);
    assert_eq!(tokens("Echo-Shaft"), ["EchoShaft", "echoshaft"]);
}

fn shared_project(gdd: &str, code: &str) -> TempDir {
    let root = tmp();
    mkdir(&root.join("docs"));
    write(
        &root.join("docs/GDD.md"),
        &format!("{gdd}\n# rest of a large document\n{}", "x".repeat(500)),
    );
    let scripts = root.join("Assets/Modules/M/Scripts");
    mkdir(&scripts);
    write(&format!("{scripts}/Code.cs"), code);
    root
}

const TWO_GATES: &str = "\n## Cave features\n\n| Stage | Feature | Effect |\n|---|---|---|\n| Cave 1 | Gate (one-way) | in only |\n| Cave 2 | Gate (two-way) | both |\n";

#[test]
fn reports_both_variants_missing_when_only_the_shared_name_exists() {
    let root = shared_project(TWO_GATES, "public sealed class Gate {}");
    let report = assess(&root);
    assert_eq!(report.scheduled, 2);
    assert_eq!(missing(&report), ["Gate (one-way)", "Gate (two-way)"]);
}

#[test]
fn accepts_each_variants_own_spelling() {
    let root = shared_project(
        TWO_GATES,
        "public class GateOneWay {}\npublic class GateTwoWay {}",
    );
    assert_eq!(assess(&root).missing, []);
}

#[test]
fn reads_the_schedule_in_every_flattened_shape() {
    let shapes = [
        (
            "one cell per line",
            "Stage\nFeature\nEffect\nCave 1\nVent\nPushes",
        ),
        (
            "a blank line between cells",
            "Stage\n\nFeature\n\nEffect\n\nCave 1\n\nVent\n\nPushes",
        ),
        (
            "the element column first",
            "Feature\nStage\nEffect\nVent\nCave 1\nPushes",
        ),
        (
            "tab-separated rows",
            "Stage\tFeature\tEffect\nCave 1\tVent\tPushes",
        ),
        ("two columns", "Stage\nFeature\nCave 1\nVent"),
        (
            "five columns",
            "Stage\nFeature\nEffect\nArt\nSound\nCave 1\nVent\nPushes\nvent.png\nhiss.wav",
        ),
        (
            "the element column first AND blank-separated",
            "Feature\n\nStage\n\nEffect\n\nVent\n\nCave 1\n\nPushes",
        ),
    ];
    for (name, doc) in shapes {
        assert_eq!(extract(doc), els(&[("Cave 1", "Vent")]), "{name}");
        assert!(present(doc), "{name}");
    }
}

#[test]
fn a_blank_line_between_rows_is_a_separator() {
    let with_separators = "Stage\nFeature\nEffect\nCave 1\nVent\nPushes\n\nCave 2\nMoss\nGlows";
    assert_eq!(
        extract(with_separators),
        els(&[("Cave 1", "Vent"), ("Cave 2", "Moss")])
    );
}

#[test]
fn the_coverage_report_says_a_schedule_was_present_but_unreadable() {
    let root = tmp();
    mkdir(&root.join("docs"));
    write(
        &root.join("docs/GDD.md"),
        &format!(
            "## Cave features\n\nStage\nFeature\nEffect\nthe rows of this table were lost in conversion.\n{}",
            "x".repeat(500)
        ),
    );
    let report = assess(&root);
    assert_eq!(report.scheduled, 0);
    assert!(report.schedule_unreadable);
    write(
        &root.join("docs/GDD.md"),
        &format!(
            "# GDD\n\nA cave-mapping game with 37 caves.\n{}",
            "x".repeat(500)
        ),
    );
    assert!(!assess(&root).schedule_unreadable);
}

#[test]
fn says_a_schedule_is_present_even_when_its_rows_cannot_be_read() {
    let unreadable = "Stage\nFeature\nEffect\nthe rows of this table were lost in conversion.";
    assert_eq!(extract(unreadable), []);
    assert!(present(unreadable));
    assert!(!present("# GDD\n\nA cave-mapping game with 37 caves."));
    assert!(present(GDD_SNIPPET));
}

const HEADER_PAIRS: [(&str, &str, &str, &str); 15] = [
    ("Unlock", "Element", "Shift 2", "Copper Kettle"),
    ("Unlocks", "Elements", "Orbit 4", "Tether Drone"),
    ("Unlocked", "Feature", "Dig 3", "Soft Brush"),
    ("Unlock at", "Features", "Week 6", "Sourdough Starter"),
    ("Unlocks at", "Mechanic", "Act 2", "Trapdoor Cue"),
    ("Unlocked at", "Mechanics", "Ward 5", "Night Rounds"),
    ("Introduced", "Item", "Depot 7", "Signal Lamp"),
    ("Introduced at", "Items", "Loom 3", "Flying Shuttle"),
    ("Level", "Obstacle", "12", "Fog Bank"),
    ("Levels", "Obstacles", "14-16", "Crosswind"),
    ("Stage", "Content", "Ch9", "Choir Loft"),
    ("Arrive", "Name", "Night 3", "Lantern Moth"),
    ("Arrives", "Element", "Floor 8", "Freight Lift"),
    ("From", "Item", "Term 2", "Chalk Slate"),
    ("When", "Feature", "Month 10", "Tax Ledger"),
];

#[test]
fn reads_a_flattened_two_column_table_under_every_header_pair() {
    for (when, what, unlock, name) in HEADER_PAIRS {
        let doc = [when, what, unlock, name].join("\n");
        assert_eq!(extract(&doc), els(&[(unlock, name)]), "{when} / {what}");
        assert!(present(&doc), "{when} / {what}");
    }
}

#[test]
fn a_header_word_in_a_rows_second_cell_is_a_repeated_header() {
    let acts = [
        "| Act 1 | Item | Effect |",
        "| --- | --- | --- |",
        "| 3 | Copper Kettle | boils twice as fast |",
        "| 7 | Tea Cosy | keeps a pot warm |",
        "| Act 2 | Item | Effect |",
        "| 12 | Samovar | serves a whole table |",
    ]
    .join("\n");
    assert_eq!(
        extract_names(&acts),
        ["Copper Kettle", "Tea Cosy", "Samovar"]
    );
    assert_eq!(
        extract("| Arrives | Item |\n|---|---|\n| Night 2 | Lantern Moth |"),
        els(&[("Night 2", "Lantern Moth")])
    );
}

#[test]
fn words_outside_both_sets_do_not_make_a_schedule() {
    assert_eq!(extract("Chapter\nCharacter\nCh1\nThe Ferryman"), []);
    assert!(!present("Chapter\nCharacter\nCh1\nThe Ferryman"));
}

#[test]
fn folds_blank_separated_cells_from_the_headers_parity() {
    let cell = els(&[("Cave 1", "Vent")]);
    for doc in [
        "\nStage\n\nFeature\n\nEffect\n\nCave 1\n\nVent\n\nPushes",
        "# GDD\n\nStage\n\nFeature\n\nEffect\n\nCave 1\n\nVent\n\nPushes",
        "# GDD\nA game about caves.\n\nStage\n\nFeature\n\nEffect\n\nCave 1\n\nVent\n\nPushes",
    ] {
        assert_eq!(extract(doc), cell, "{doc:?}");
    }
}

#[test]
fn reads_a_blank_separated_table_whose_rows_are_separated_too() {
    assert_eq!(
        extract("Feature\n\nStage\n\nRotor\n\nCave 1\n\n\nMagnet\n\nCave 2"),
        els(&[("Cave 1", "Rotor"), ("Cave 2", "Magnet")])
    );
}

fn flat(doc: &str) -> (Vec<ScheduledElement>, bool) {
    let mut partial = false;
    let found = extract_flattened_schedule(doc, Some(&mut partial)).expect("extract");
    (found, partial)
}

#[test]
fn says_so_when_the_last_row_is_cut_short() {
    let (found, partial) = flat("Stage\nFeature\nCave 1\nRotor\nCave 2");
    assert_eq!(found, els(&[("Cave 1", "Rotor")]));
    assert!(partial);
}

#[test]
fn steps_over_two_blank_lines_between_rows() {
    let doubled = "Stage\nFeature\nEffect\nCave 1\nVent\nPushes\n\n\nCave 2\nMoss\nGlows\n\n\nCave 3\nSeam\nShines";
    assert_eq!(
        extract(doubled),
        els(&[("Cave 1", "Vent"), ("Cave 2", "Moss"), ("Cave 3", "Seam")])
    );
}

#[test]
fn says_so_when_it_stopped_part_way_through_a_table() {
    let broken = "Stage\nFeature\nEffect\nCave 1\nVent\nPushes\nthis sentence is not a row of the table at all, it is prose\nCave 9\nSeam\nShines";
    let (found, partial) = flat(broken);
    assert_eq!(found, els(&[("Cave 1", "Vent")]));
    assert!(partial);
    assert!(!flat("Stage\nFeature\nEffect\nCave 1\nVent\nPushes\nCave 2\nMoss\nGlows").1);
    assert!(
        !flat("Stage\nFeature\nEffect\nCave 1\nVent\nPushes\nThe elements above arrive in order.\nNothing below this line is a row.\nThe end.").1
    );
}

// The TypeScript skips this on win32.
#[cfg(unix)]
#[test]
fn stops_on_a_symlink_cycle_and_reports_a_partial_corpus() {
    let root = tmp();
    mkdir(&root.join("docs"));
    write(&root.join("docs/GDD.md"), GDD_SNIPPET);
    let assets = root.join("Assets");
    mkdir(&assets);
    write(&format!("{assets}/Drone.cs"), "public class Drone {}");
    for link in ["a", "b"] {
        std::os::unix::fs::symlink(&assets, format!("{assets}/{link}")).expect("symlink");
    }

    let report = assess(&root);
    assert_eq!(report.scheduled, 5);
    assert!(report.corpus_partial);
}

fn table(header: &str, rows: &[&str]) -> String {
    // header.replace(/[^|]+/g, "---")
    let mut rule = String::new();
    let mut in_run = false;
    for c in header.chars() {
        if c == '|' {
            rule.push('|');
            in_run = false;
        } else if !in_run {
            rule.push_str("---");
            in_run = true;
        }
    }
    let mut lines = vec![header.to_owned(), rule];
    lines.extend(rows.iter().map(|r| (*r).to_owned()));
    lines.join("\n")
}

fn demands_nothing(cases: &[(&str, String)]) {
    for (what, doc) in cases {
        assert_eq!(extract(doc), [], "{what}");
    }
}

#[test]
fn a_numbered_table_that_cannot_be_a_schedule_demands_no_element() {
    demands_nothing(&[
        (
            "a revision history",
            table(
                "| Version | Date | Changes |",
                &[
                    "| 1.0 | 2026-01-05 | Added the shop section |",
                    "| 2 | 2026-02-01 | Cut the dusk mode |",
                ],
            ),
        ),
        (
            "a headerless revision history",
            "| v0.2 | Added the shop section |\n| 1.0 | Cut the dusk mode |".to_owned(),
        ),
        (
            "a milestone plan",
            table("| Week | Goal |", &["| Week 1 | Grey-box the pond |"]),
        ),
        (
            "a controls list",
            table(
                "| # | Control |",
                &["| 1 | Tap to plant |", "| 2 | Swipe to prune |"],
            ),
        ),
        (
            "a key list",
            table("| No | Key | Action |", &["| 1 | Space | Jump |"]),
        ),
        (
            "a Turkish revision history",
            table("| Sürüm | Değişiklik |", &["| 2 | Dükkan eklendi |"]),
        ),
    ]);
}

#[test]
fn reads_the_schedule_that_follows_such_a_table() {
    let doc = [
        table("| Version | Changes |", &["| 2 | Added the shop section |"]),
        String::new(),
        table("| # | Obstacle |", &["| 3 | Reed Wall |"]),
        String::new(),
        table("| Year | Variety |", &["| Y1 | Quince |"]),
    ]
    .join("\n");
    assert_eq!(extract_names(&doc), ["Reed Wall", "Quince"]);
}

#[test]
fn reads_a_schedule_that_also_prices_each_element() {
    let doc = "| Day | Tool | Cost |\n|---|---|---|\n| 3 | Rake | 40 |";
    assert_eq!(extract(doc), els(&[("3", "Rake")]));
}

#[test]
fn an_ordinary_element_schedule_is_read_whatever_numbers_its_rows() {
    let cases: [(&str, String, &[&str]); 8] = [
        (
            "a numbered first column",
            table("| # | Tool |", &["| 1 | Reed Rake |", "| 2 | Moss Brush |"]),
            &["Reed Rake", "Moss Brush"],
        ),
        (
            "an id column",
            table("| ID | Visitor |", &["| 1 | Grey Heron |"]),
            &["Grey Heron"],
        ),
        (
            "'key' inside a header",
            table("| Garden | Key plant |", &["| 1 | Quince |"]),
            &["Quince"],
        ),
        (
            "'control' inside a header",
            table("| Garden | New Control |", &["| 1 | Long Press |"]),
            &["Long Press"],
        ),
        (
            "a phase column",
            table("| Phase | Visitor |", &["| Phase 1 | Grey Heron |"]),
            &["Grey Heron"],
        ),
        (
            "a week column that unlocks",
            table("| Week | Unlock |", &["| Week 1 | Paper Lantern |"]),
            &["Paper Lantern"],
        ),
        (
            "headerless garden.bed ids",
            "| 1.1 | Quince Bed |\n| 1.2 | Reed Bridge |".to_owned(),
            &["Quince Bed", "Reed Bridge"],
        ),
        (
            "dotted ids under a plain header",
            table("| Bed | Planting |", &["| 1.1 | Quince |"]),
            &["Quince"],
        ),
    ];
    for (what, doc, names) in cases {
        assert_eq!(extract_names(&doc), names, "{what}");
    }
}

#[test]
fn a_history_or_a_plan_demands_no_element() {
    demands_nothing(&[
        (
            "a dated headerless history",
            "| 1.0 | 2026-01-05 | Shop section |\n| 1.1 | 2026-02-01 | Dusk mode |".to_owned(),
        ),
        (
            "a history whose later row reads as a change",
            "| 1.0 | Economy pass |\n| 1.1 | Removed the dusk mode |".to_owned(),
        ),
        (
            "a phase plan",
            table("| Phase | Goal |", &["| Phase 1 | Grey-box the pond |"]),
        ),
        (
            "a numbered task list",
            table("| # | Task |", &["| 1 | Plant the quince |"]),
        ),
        (
            "a phase description",
            table(
                "| Phase | Description |",
                &["| Phase 1 | Grey-box the pond |"],
            ),
        ),
    ]);
}
