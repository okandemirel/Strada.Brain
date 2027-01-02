//! One script of this unit: its bench, its places and the comparison.

use sb_js::json::Value;
use sb_replay::shadow::{Bench, Effects, Entry, Side};

use super::{anchor, expected::Expected, normal, world};

/// A bench whose paths are the same in every run, with the databases read by their rows.
pub fn bench(name: &str) -> Bench {
    let mut bench = Bench::at(&format!("/tmp/sb-cmp/{name}")).unwrap();
    // A boot alone takes half a minute on 3 processors at load 50 (W12-CMP4).
    bench.patience = std::time::Duration::from_secs(420);
    bench.with_databases(Box::new(|file| {
        let connection = sb_sqlite::open_database(file).map_err(|e| e.to_string())?;
        sb_replay::schema::dump(|sql| {
            sb_sqlite::all(&connection, sql, &[])
                .map(|rows| rows.into_iter().map(Value::Object).collect())
                .map_err(|e| e.to_string())
        })
    }))
}

/// The text of the place, and what stands for it.
fn places(bench: &Bench, web: u16, more: &[(String, &'static str)]) -> Vec<(String, &'static str)> {
    let sink = bench.sink_origin().expect("a sink");
    let mut places = vec![
        (format!("{}/install/src", bench.root()), "<src>"),
        (format!("{}/src", world::repository()), "<src>"),
        (world::repository(), "<repo>"),
        (bench.root(), "<root>"),
        (sink.clone(), "<sink>"),
        (sink.replace("http://", ""), "<sink-host>"),
        (web.to_string(), "<web>"),
    ];
    places.extend(more.iter().cloned());
    places
}

/// Every database was read by its rows: the schema gate compares all of them.
fn schema_gate(name: &str, effects: &Effects) {
    let mut seen = 0;
    for (path, entry) in &effects.tree {
        match entry {
            Entry::Database { .. } => seen += 1,
            Entry::File {
                unread: Some(why), ..
            } => panic!("{name}: {path} was not read as a database: {why}"),
            _ => {}
        }
    }
    assert!(seen > 0, "{name}: no database was read");
}

pub struct Ran {
    pub effects: Effects,
    pub frames: Vec<String>,
}

/// Runs `run` for the port (and, asked for, the original) and holds it against the recording.
/// A recording run writes the original's instead. `more` names further places.
pub fn compare(
    bench: &Bench,
    web: u16,
    name: &str,
    expected: &[Expected],
    more: &[(String, &'static str)],
    run: impl FnMut(Side) -> Ran,
) {
    held(bench, web, name, expected, more, run, false);
}

/// For a script whose start home the original makes afresh each time: the port is laid beside the
/// original on the same home, not beside a recording made on another one.
pub fn compare_live(
    bench: &Bench,
    web: u16,
    name: &str,
    expected: &[Expected],
    run: impl FnMut(Side) -> Ran,
) {
    held(bench, web, name, expected, &[], run, true);
}

fn held(
    bench: &Bench,
    web: u16,
    name: &str,
    expected: &[Expected],
    more: &[(String, &'static str)],
    mut run: impl FnMut(Side) -> Ran,
    live: bool,
) {
    let recording = anchor::recording(name);
    if std::env::var_os("SB_CMP3_RECORD").is_some() && recording.is_none() {
        return;
    }
    let mut sections = |side: Side| {
        let ran = run(side);
        schema_gate(name, &ran.effects);
        normal::sections(&ran.effects, &ran.frames, places(bench, web, more))
    };
    if let Some(out) = recording {
        let original = sections(world::original());
        anchor::record(&out, name, &original);
        return;
    }
    if live {
        let original = sections(world::original());
        keep(name, "original", &original);
        let port = sections(world::port_side());
        keep(name, "port", &port);
        let left = normal::against(normal::report(&original, &port), expected);
        assert!(
            left.is_empty(),
            "{name}: {} differences:\n{}",
            left.len(),
            left.join("\n")
        );
        return;
    }
    let mut left = Vec::new();
    if std::env::var_os("SB_CMP3_LIVE").is_some() {
        let original = sections(world::original());
        keep(name, "original", &original);
        left.extend(anchor::against(name, "original", &original, &[]));
    }
    let port = sections(world::port_side());
    keep(name, "port", &port);
    left.extend(anchor::against(name, "port", &port, expected));
    assert!(
        left.is_empty(),
        "{name}: {} differences:\n{}",
        left.len(),
        left.join("\n")
    );
}

/// With `SB_CMP3_REPORT=<prefix>`, both sides' sections as text, for a reader.
fn keep(name: &str, side: &str, sections: &anchor::Sections) {
    if let Ok(prefix) = std::env::var("SB_CMP3_REPORT") {
        std::fs::write(format!("{prefix}.{name}.{side}"), normal::written(sections)).unwrap();
    }
}

/// The expected differences of a start with another channel than the web: the launcher prepares
/// nothing for one, on either side.
#[allow(dead_code)]
pub fn not_web() -> Vec<super::expected::Expected> {
    let mut out = super::expected::all();
    out.retain(|(_, line, _)| *line != "Preparing Strada build...");
    out
}
