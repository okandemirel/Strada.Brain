//! `writeSkillConfig` where its folder cannot be made: the cases of
//! `fixtures/sb-extensions/F1-DIFF/record-mkdir.ts`, recorded from the original.

#![allow(clippy::unwrap_used)]

mod common;

use common::Sandbox;
use sb_contracts::skills::types::SkillConfig;
use sb_extensions::skills::skill_config::write_skill_config;
use sb_js::json::{self, Value};

/// `symlinkSync`, on either system.
fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    sb_log::node_fs::symlink(
        target.as_ref().to_str().unwrap(),
        link.as_ref().to_str().unwrap(),
    )
}

#[test]
fn a_folder_that_cannot_be_made_is_worded_as_the_original_words_it() {
    let cases = json::parse(include_str!(
        "../../../fixtures/sb-extensions/F1-DIFF/mkdir.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let text = |key| {
            case.get(key)
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
        };
        let home = text("home").unwrap();
        let wanted = text("error");
        let s = Sandbox::new(&json::parse("[]").unwrap());
        let root = format!("{}/mk", s.t);
        std::fs::create_dir_all(format!("{root}/ok")).unwrap();
        std::fs::write(format!("{root}/file"), "").unwrap();
        symlink("nowhere", format!("{root}/dangle")).unwrap();
        symlink("loop", format!("{root}/loop")).unwrap();
        s.world.env.set("STRADA_HOME", &format!("{root}/{home}"));
        let world = s.world.clone();
        let got = sb_rt::run(async move {
            write_skill_config(world, SkillConfig::default())
                .await
                .err()
                .map(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(
            got.map(|e| e.replace(&root, "<T>")).as_deref(),
            wanted.as_deref(),
            "{home}"
        );
    }
}
