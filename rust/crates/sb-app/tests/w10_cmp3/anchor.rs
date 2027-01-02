//! The recorded original: what it did in a script, as `normal::sections` gives it, is a fixture
//! of one case. `record.ts` writes it (`SB_CMP3_RECORD` names the file); every later run of the
//! script is laid beside it.

use std::path::PathBuf;

use sb_js::json::{self, Value};

use super::expected::Expected;

pub type Sections = Vec<(String, Vec<String>)>;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-CMP3"
    ))
    .join(format!("{name}.json"))
}

/// Whether the recordings are of this system. They were made on Linux, where the scratch folder is
/// what it is named. On macOS `/tmp` is a link: both daemons spell the folder `/private/tmp/..`,
/// and vault ids (hashes of the path), prompt lengths and the world's fingerprint go with it. There
/// the original runs beside the port.
pub fn of_this_system() -> bool {
    !cfg!(target_os = "macos")
}

/// The file `record.ts` asked for, when it asked for this script.
pub fn recording(name: &str) -> Option<PathBuf> {
    let out = PathBuf::from(std::env::var_os("SB_CMP3_RECORD")?);
    (out.file_stem()? == name).then_some(out)
}

/// Writes the original's sections as the fixture of `name`.
pub fn record(out: &std::path::Path, name: &str, sections: &Sections) {
    let held = sections
        .iter()
        .map(|(section, lines)| {
            Value::Array(vec![
                Value::from(section.as_str()),
                Value::Array(lines.iter().map(|l| Value::from(l.as_str())).collect()),
            ])
        })
        .collect();
    let case = sb_replay::object([
        ("name", name.into()),
        ("op", "shadow".into()),
        ("ok", Value::Array(held)),
    ]);
    let text = json::stringify(&sb_replay::object([("cases", Value::Array(vec![case]))]))
        .expect("sections are JSON");
    std::fs::write(out, format!("{text}\n")).expect("the fixture");
}

/// The recorded sections, if the script has a fixture.
pub fn recorded(name: &str) -> Option<Sections> {
    let path = fixture(name);
    if !sb_replay::exists(&path) {
        return None;
    }
    let cases = sb_replay::load_here(&path).expect("a readable fixture");
    let case = cases
        .into_iter()
        .find(|c| c.name == name)
        .expect("the case");
    let sb_replay::Outcome::Ok(Value::Array(ref sections)) = case.expect else {
        panic!("{name}: not sections");
    };
    let text = |v: &Value| v.as_str().expect("text").to_string_lossy();
    Some(
        sections
            .iter()
            .map(|s| {
                let pair = s.as_array().expect("a pair");
                let lines = pair[1].as_array().expect("lines");
                (text(&pair[0]), lines.iter().map(text).collect())
            })
            .collect(),
    )
}

/// What `run` did against the recording: every difference that `expected` does not name.
pub fn against(name: &str, who: &str, run: &Sections, expected: &[Expected]) -> Vec<String> {
    let Some(original) = recorded(name) else {
        return vec![format!("{name}: no recording")];
    };
    super::normal::against(super::normal::report(&original, run), expected)
        .into_iter()
        .map(|line| format!("{name} ({who}): {line}"))
        .collect()
}
