//! What the original did in each scenario, recorded under `fixtures/sb-app/W10-CMP2/`: a list
//! of named sections, normalised, in the order of the steps. A run without `SB_CMP2_LIVE`
//! compares the port with it; `SB_CMP2_RECORD` writes it, from two runs of the original that
//! agree.

use std::path::PathBuf;

use sb_js::json::{self, Value};

use super::stage::Steps;

/// Whether the recordings are of this system. They were made on Linux; on macOS the scratch
/// folder lies behind a link and is longer, and what a daemon says and stores goes with it. There
/// the original runs beside the port.
pub fn of_this_system() -> bool {
    !cfg!(target_os = "macos")
}

fn file(scenario: &str) -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-CMP2"
    ))
    .join(format!("{scenario}.json"))
}

pub fn write(scenario: &str, sections: &Steps) {
    let text = |s: &str| json::stringify(&Value::from(s)).expect("a string is JSON");
    let mut out = String::from("[\n");
    for (at, (name, lines)) in sections.iter().enumerate() {
        let lines: Vec<String> = lines.iter().map(|l| text(l)).collect();
        let comma = if at + 1 < sections.len() { "," } else { "" };
        out.push_str(&format!(
            "[{},[\n{}\n]]{comma}\n",
            text(name),
            lines.join(",\n")
        ));
    }
    out.push_str("]\n");
    let to = file(scenario);
    std::fs::create_dir_all(to.parent().expect("a folder")).expect("the fixtures folder");
    std::fs::write(to, out).expect("the fixture is written");
}

pub fn read(scenario: &str) -> Steps {
    let file = file(scenario);
    let text = sb_replay::read_to_string(&file)
        .unwrap_or_else(|e| panic!("{}: {e}; record with SB_CMP2_RECORD=1", file.display()));
    let value = json::parse(&text).expect("a JSON fixture");
    let words = |v: &Value| {
        v.as_str()
            .map(|s| s.to_string_lossy())
            .expect("a string in the fixture")
    };
    value
        .as_array()
        .expect("a list of sections")
        .iter()
        .map(|section| {
            let pair = section.as_array().expect("a name and its lines");
            let name = words(pair.first().expect("a name"));
            let lines = pair
                .get(1)
                .and_then(Value::as_array)
                .expect("lines")
                .iter()
                .map(words)
                .collect();
            (name, lines)
        })
        .collect()
}
