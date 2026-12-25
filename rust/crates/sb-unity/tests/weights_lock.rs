//! `assets-local/weights-lock.test.ts`: the weights lock (CMP-13).

#![allow(clippy::unwrap_used)]

mod local_common;

use local_common::{Dir, names, text};
use sb_js::json;
use sb_unity::assets_local::weights_lock::{
    WEIGHTS_LOCK_FILE, WeightsPin, WeightsPinOrigin, pin_for, read_weights_lock, record_weights_pin,
};

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

fn pin(
    weights_ref: &str,
    revision: &str,
    at: &str,
    origin: Option<WeightsPinOrigin>,
) -> WeightsPin {
    WeightsPin {
        weights_ref: weights_ref.into(),
        revision: revision.to_owned(),
        recorded_at: at.into(),
        origin,
    }
}

fn world() -> (Dir, String) {
    let dir = Dir::new("weights-lock");
    let path = dir.path(WEIGHTS_LOCK_FILE);
    (dir, path)
}

#[test]
fn no_lock_file_is_nothing_pinned_yet() {
    let (_dir, path) = world();
    assert_eq!(read_weights_lock(&path), Ok(Vec::new()));
}

#[test]
fn records_a_pin_next_to_the_others_and_leaves_no_temp_file() {
    let (dir, path) = world();
    record_weights_pin(
        &path,
        "sd15",
        &pin("org/sd15", &sha('a'), "t1", None),
        false,
    )
    .unwrap();
    record_weights_pin(
        &path,
        "sdxl",
        &pin("org/sdxl", &sha('b'), "t2", None),
        false,
    )
    .unwrap();
    let pins = read_weights_lock(&path).unwrap();
    assert_eq!(
        pin_for(&pins, "sd15", "org/sd15").map(|p| p.revision.clone()),
        Some(sha('a'))
    );
    assert_eq!(
        pin_for(&pins, "sdxl", "org/sdxl").map(|p| p.revision.clone()),
        Some(sha('b'))
    );
    assert_eq!(names(&dir.0), [WEIGHTS_LOCK_FILE]);
    let file = json::parse(&text(&path)).unwrap();
    assert!(matches!(file.get("version"), Some(json::Value::Number(n)) if *n == 1.0));
}

#[test]
fn a_pin_applies_only_to_its_own_weights_repo() {
    let (_dir, path) = world();
    record_weights_pin(&path, "sd15", &pin("org/sd15", &sha('a'), "t", None), false).unwrap();
    let pins = read_weights_lock(&path).unwrap();
    assert_eq!(pin_for(&pins, "sd15", "org/other"), None);
    assert_eq!(pin_for(&pins, "toString", "org/sd15"), None);
}

#[test]
fn a_lock_that_is_not_valid_pins_is_an_error_and_is_not_overwritten() {
    let (_dir, path) = world();
    for body in [
        "{ torn",
        "[]",
        r#"{"version":2,"models":{}}"#,
        r#"{"version":1,"models":{"sd15":{"weightsRef":"org/sd15","revision":"main","recordedAt":"t"}}}"#,
    ] {
        std::fs::write(&path, body).unwrap();
        assert!(read_weights_lock(&path).is_err(), "{body}");
        let refused =
            record_weights_pin(&path, "sdxl", &pin("org/sdxl", &sha('b'), "t", None), false)
                .unwrap_err();
        assert!(refused.to_string().contains(WEIGHTS_LOCK_FILE), "{body}");
        assert_eq!(text(&path), body);
    }
}

#[test]
fn reads_a_lock_without_origins_and_keeps_each_origin_as_written() {
    let (_dir, path) = world();
    let entry = format!(
        r#""weightsRef":"org/sd15","revision":"{}","recordedAt":"t1""#,
        sha('a')
    );
    let old = pin("org/sd15", &sha('a'), "t1", None);
    std::fs::write(
        &path,
        format!(r#"{{"version":1,"models":{{"sd15":{{{entry}}}}}}}"#),
    )
    .unwrap();
    assert_eq!(
        read_weights_lock(&path),
        Ok(vec![("sd15".into(), old.clone())])
    );
    let adopted = pin("org/sdxl", &sha('b'), "t2", Some(WeightsPinOrigin::Disk));
    record_weights_pin(&path, "sdxl", &adopted, false).unwrap();
    let pins = read_weights_lock(&path).unwrap();
    assert_eq!(
        pin_for(&pins, "sdxl", "org/sdxl").unwrap().origin,
        Some(WeightsPinOrigin::Disk)
    );
    assert_eq!(pin_for(&pins, "sd15", "org/sd15"), Some(&old));
    let file = json::parse(&text(&path)).unwrap();
    let written = file.get("models").and_then(|m| m.get("sd15")).unwrap();
    assert!(written.get("origin").is_none());
    std::fs::write(
        &path,
        format!(r#"{{"version":1,"models":{{"sd15":{{{entry},"origin":"elsewhere"}}}}}}"#),
    )
    .unwrap();
    assert!(read_weights_lock(&path).is_err());
}

#[test]
fn keep_existing_never_replaces_an_entry() {
    let (dir, path) = world();
    record_weights_pin(
        &path,
        "sd15",
        &pin("org/old-repo", &sha('a'), "t", None),
        false,
    )
    .unwrap();
    let before = text(&path);
    let disk = Some(WeightsPinOrigin::Disk);
    let again =
        record_weights_pin(&path, "sd15", &pin("org/sd15", &sha('b'), "t", disk), true).unwrap();
    assert!(!again);
    assert_eq!(text(&path), before);
    assert!(
        record_weights_pin(&path, "sdxl", &pin("org/sdxl", &sha('b'), "t", disk), true).unwrap()
    );
    assert_eq!(names(&dir.0), [WEIGHTS_LOCK_FILE]);
}

#[test]
fn only_a_full_commit_sha_can_be_pinned() {
    let (dir, path) = world();
    let refused =
        record_weights_pin(&path, "sd15", &pin("org/sd15", "main", "t", None), false).unwrap_err();
    assert!(refused.to_string().contains("not a commit"));
    assert_eq!(names(&dir.0), Vec::<String>::new());
}
