//! `src/skills/skill-config.test.ts`. The original mocks `node:fs`; here the file is a real one in
//! a sandbox, and a failing call is made to fail by what stands at the path (a directory, which
//! fails for root too).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use common::Sandbox;
use sb_contracts::skills::types::{SkillConfig, SkillConfigEntry};
use sb_extensions::skills::skill_config::{
    read_skill_config, set_skill_enabled, write_skill_config,
};
use sb_js::json::{self, Object, Value};

fn sandbox() -> Sandbox {
    Sandbox::new(&json::parse("[]").unwrap())
}

fn target(s: &Sandbox) -> String {
    sb_js::path::join(&[&s.t, "home/skills.json"])
}

fn seed(s: &Sandbox, text: &str) {
    std::fs::create_dir_all(format!("{}/home", s.t)).unwrap();
    std::fs::write(target(s), text).unwrap();
}

fn read(s: &Sandbox) -> SkillConfig {
    let world = s.world.clone();
    sb_rt::run(async move { read_skill_config(world).await }).unwrap()
}

fn write(s: &Sandbox, config: SkillConfig) -> Result<(), String> {
    let world = s.world.clone();
    sb_rt::run(async move {
        write_skill_config(world, config)
            .await
            .map_err(|e| e.to_string())
    })
    .unwrap()
}

fn set_enabled(s: &Sandbox, name: &str, enabled: bool) -> Result<(), String> {
    let world = s.world.clone();
    let name = name.to_owned();
    sb_rt::run(async move {
        set_skill_enabled(world, name, enabled)
            .await
            .map_err(|e| e.to_string())
    })
    .unwrap()
}

fn entry<'a>(config: &'a SkillConfig, name: &str) -> Option<&'a SkillConfigEntry> {
    config
        .entries
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, e)| e)
}

fn written(path: &str) -> Value {
    json::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn saved(path: &str, name: &str) -> Value {
    written(path)
        .get("entries")
        .and_then(|e| e.get(name))
        .cloned()
        .unwrap()
}

fn files_in(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn one_gmail() -> SkillConfig {
    let mut config = SkillConfig::default();
    config.entries.push((
        "gmail".to_owned(),
        SkillConfigEntry {
            enabled: true,
            ..SkillConfigEntry::default()
        },
    ));
    config
}

/// The temp file and the target the rename that failed named.
fn renamed(message: &str) -> (String, String) {
    let (_, rest) = message.split_once("rename '").unwrap();
    let (temp, rest) = rest.split_once("' -> '").unwrap();
    let (target, _) = rest.split_once('\'').unwrap();
    (temp.to_owned(), target.to_owned())
}

/// A directory with something in it where the file goes: the rename over it fails.
fn block_rename(s: &Sandbox) {
    let _ = std::fs::remove_file(target(s));
    std::fs::create_dir_all(format!("{}/in-the-way", target(s))).unwrap();
}

#[test]
fn returns_default_empty_config_when_file_does_not_exist() {
    let s = sandbox();
    assert_eq!(read(&s), SkillConfig::default());
}

#[test]
fn parses_and_returns_valid_config_from_file() {
    let s = sandbox();
    seed(
        &s,
        r#"{"entries":{"gmail":{"enabled":true,"env":{"API_KEY":"abc"}}}}"#,
    );
    let config = read(&s);
    let gmail = entry(&config, "gmail").unwrap();
    assert!(gmail.enabled);
    let env: Object = [("API_KEY", Value::from("abc"))].into_iter().collect();
    assert_eq!(gmail.env, Some(env));
}

#[test]
fn marks_a_file_with_invalid_json_unreadable_instead_of_treating_it_as_empty() {
    let s = sandbox();
    seed(&s, "not-json{{{");
    let config = read(&s);
    assert!(config.entries.is_empty());
    let why = config.unreadable.unwrap().to_string_lossy();
    assert!(why.contains("invalid JSON"), "{why}");
}

#[test]
fn marks_a_file_it_cannot_read_unreadable_only_a_missing_file_is_empty() {
    let s = sandbox();
    std::fs::create_dir_all(target(&s)).unwrap();
    let why = read(&s).unreadable.unwrap().to_string_lossy();
    assert!(why.contains("EISDIR"), "{why}");
}

fn inode(path: &str) -> u64 {
    let found = std::fs::metadata(path).unwrap();
    sb_log::node_fs::identity(&found, path).unwrap().1
}

#[test]
fn returns_default_when_entries_field_is_missing() {
    let s = sandbox();
    seed(&s, r#"{"version":1}"#);
    assert_eq!(read(&s), SkillConfig::default());
}

#[test]
fn creates_directory_and_writes_config_file() {
    let s = sandbox();
    let home = format!("{}/home", s.t);
    assert!(!Path::new(&home).exists());
    write(&s, one_gmail()).unwrap();
    assert!(Path::new(&home).is_dir());
    let text = std::fs::read_to_string(target(&s)).unwrap();
    assert!(text.contains("\"gmail\""));
    assert_eq!(files_in(&home), ["skills.json"]);

    // Written to a temp file beside it, then renamed over it: the old file is replaced, not
    // rewritten.
    let kept = format!("{home}/kept");
    std::fs::hard_link(target(&s), &kept).unwrap();
    let before = inode(&kept);
    write(&s, SkillConfig::default()).unwrap();
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), text);
    assert_ne!(inode(&target(&s)), before);

    block_rename(&s);
    let (temp, to) = renamed(&write(&s, one_gmail()).unwrap_err());
    assert_eq!(to, target(&s));
    assert!(
        temp.starts_with(&format!("{to}.")) && temp.ends_with(".tmp"),
        "{temp}"
    );
}

#[test]
fn never_truncates_skills_json_in_place_and_removes_its_temp_file_when_the_rename_fails() {
    let s = sandbox();
    block_rename(&s);
    let message = write(&s, SkillConfig::default()).unwrap_err();
    // Windows refuses a rename onto a directory with `EPERM`, in Node too.
    let code = if cfg!(windows) { "EPERM" } else { "EISDIR" };
    assert!(message.contains(code), "{message}");
    let (temp, to) = renamed(&message);
    assert_ne!(temp, to);
    assert!(!Path::new(&temp).exists());
    assert_eq!(files_in(&format!("{}/home", s.t)), ["skills.json"]);
}

#[test]
fn does_not_persist_the_unreadable_marker() {
    let s = sandbox();
    let config = SkillConfig {
        unreadable: Some("x".into()),
        ..SkillConfig::default()
    };
    write(&s, config).unwrap();
    assert_eq!(
        written(&target(&s)),
        json::parse(r#"{"entries":{}}"#).unwrap()
    );
}

#[test]
fn writes_pretty_printed_json_with_trailing_newline() {
    let s = sandbox();
    write(&s, SkillConfig::default()).unwrap();
    let text = std::fs::read_to_string(target(&s)).unwrap();
    assert!(text.ends_with('\n'));
    assert!(text.contains("  "));
}

#[test]
fn creates_a_new_entry_when_skill_does_not_exist() {
    let s = sandbox();
    set_enabled(&s, "new-skill", true).unwrap();
    assert_eq!(
        saved(&target(&s), "new-skill").get("enabled"),
        Some(&Value::Bool(true))
    );
}

#[test]
fn updates_an_existing_entry_preserving_other_fields() {
    let s = sandbox();
    seed(
        &s,
        r#"{"entries":{"gmail":{"enabled":true,"env":{"KEY":"val"}}}}"#,
    );
    set_enabled(&s, "gmail", false).unwrap();
    let gmail = saved(&target(&s), "gmail");
    assert_eq!(gmail.get("enabled"), Some(&Value::Bool(false)));
    assert_eq!(
        gmail.get("env"),
        Some(&json::parse(r#"{"KEY":"val"}"#).unwrap())
    );
}

#[test]
fn refuses_to_rewrite_a_skills_json_it_cannot_parse_which_would_drop_the_other_entries() {
    let s = sandbox();
    let broken = r#"{"entries": {"compromised": {"enabled": fal"#;
    seed(&s, broken);
    let before = inode(&target(&s));
    let message = set_enabled(&s, "other", false).unwrap_err();
    assert!(message.contains("could not be read"), "{message}");
    assert_eq!(std::fs::read_to_string(target(&s)).unwrap(), broken);
    assert_eq!(inode(&target(&s)), before);
    assert_eq!(files_in(&format!("{}/home", s.t)), ["skills.json"]);
}

#[test]
fn preserves_other_skills_when_updating_one() {
    let s = sandbox();
    seed(
        &s,
        r#"{"entries":{"gmail":{"enabled":true},"slack":{"enabled":true}}}"#,
    );
    set_enabled(&s, "gmail", false).unwrap();
    assert_eq!(
        saved(&target(&s), "gmail").get("enabled"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        saved(&target(&s), "slack").get("enabled"),
        Some(&Value::Bool(true))
    );
}

#[test]
fn reads_writes_and_names_the_one_file_the_app_home_resolver_picks() {
    let s = sandbox();
    let app = format!("{}/srv/strada", s.t);
    s.world.env.set("STRADA_HOME", &app);
    let file = format!("{app}/skills.json");
    set_enabled(&s, "x", false).unwrap();
    assert_eq!(saved(&file, "x").get("enabled"), Some(&Value::Bool(false)));
    // Read from that file too: what it holds is kept by the next toggle.
    set_enabled(&s, "y", false).unwrap();
    assert!(entry(&read(&s), "x").is_some());
    assert_eq!(files_in(&app), ["skills.json"]);
    assert!(!Path::new(&format!("{}/home", s.t)).exists());
}

#[test]
fn refuses_a_toggle_over_a_file_it_cannot_read_naming_that_file_rather_than_an_empty_app_home() {
    let s = sandbox();
    let home = format!("{}/someone", s.t);
    let app = format!("{}/app", s.t);
    s.world.env.set("HOME", &home);
    s.world.env.set("USERPROFILE", &home);
    s.world.env.set("STRADA_HOME", &app);
    let legacy = sb_js::path::join(&[&home, ".strada/skills.json"]);
    std::fs::create_dir_all(&legacy).unwrap();

    let why = read(&s).unreadable.unwrap().to_string_lossy();
    assert!(why.contains("EISDIR"), "{why}");
    let message = set_enabled(&s, "other", true).unwrap_err();
    assert!(message.contains(&legacy), "{message}");
    assert!(!Path::new(&app).exists());
    assert_eq!(files_in(&format!("{home}/.strada")), ["skills.json"]);
}

#[test]
fn the_read_is_answered_in_a_later_turn_of_the_loop() {
    let s = sandbox();
    seed(&s, r#"{"skills":{}}"#);
    let world = s.world.clone();
    let went_first = sb_rt::run(async move {
        let waiting = Rc::new(Cell::new(false));
        let ran = waiting.clone();
        let other = sb_rt::start(async move {
            sb_rt::set_immediate().await;
            ran.set(true);
        });
        read_skill_config(world).await;
        let went_first = waiting.get();
        other.await;
        went_first
    })
    .unwrap();
    assert!(
        went_first,
        "what waited for the loop goes on before the file is answered"
    );
}
