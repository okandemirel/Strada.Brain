//! `common/web-static-dir.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;

use sb_config::common::web_static_dir::{dir_has_built_assets, resolve_web_static_dir};
use sb_replay::TempDir;

/// `assets`: the file in `assets/`, `Some("")` for an empty folder, `None` for none.
fn make_dir(root: &TempDir, name: &str, index: bool, assets: Option<&str>) -> String {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    if index {
        fs::write(
            format!("{dir}/index.html"),
            "<!doctype html><div id=root></div>",
        )
        .unwrap();
    }
    if let Some(file) = assets {
        fs::create_dir_all(format!("{dir}/assets")).unwrap();
        if !file.is_empty() {
            fs::write(format!("{dir}/assets/{file}"), "x").unwrap();
        }
    }
    dir
}

const JS: Option<&str> = Some("index-abc123.js");

fn built(name: &str, index: bool, assets: Option<&str>) -> bool {
    let root = TempDir::new().unwrap();
    dir_has_built_assets(&make_dir(&root, name, index, assets))
}

#[test]
fn returns_false_for_a_placeholder_dir_index_html_only_no_assets_dir() {
    assert!(!built("placeholder", true, None));
}

#[test]
fn returns_false_when_assets_dir_exists_but_holds_no_js_css() {
    assert!(!built("empty-assets", true, Some("")));
}

#[test]
fn returns_false_when_index_html_is_missing_even_if_assets_exist() {
    assert!(!built("no-index", false, JS));
}

#[test]
fn returns_false_for_a_non_existent_directory() {
    let root = TempDir::new().unwrap();
    assert!(!dir_has_built_assets(&root.join("does-not-exist")));
}

#[test]
fn returns_true_for_a_dir_with_index_html_and_a_built_js_asset() {
    assert!(built("built-js", true, JS));
}

#[test]
fn returns_true_for_a_dir_with_index_html_and_a_built_css_asset() {
    assert!(built("built-css", true, Some("index-abc123.css")));
}

#[test]
fn falls_back_to_a_built_dir_when_the_packaged_dir_only_has_a_placeholder_index_html() {
    let root = TempDir::new().unwrap();
    let packaged = make_dir(&root, "packaged", true, None);
    let mirror = make_dir(&root, "dist-mirror", true, JS);
    let portal = make_dir(&root, "portal", true, JS);
    assert_eq!(
        resolve_web_static_dir(&[packaged, mirror.clone(), portal]),
        mirror
    );
}

#[test]
fn prefers_the_packaged_dir_when_it_has_built_assets() {
    let root = TempDir::new().unwrap();
    let packaged = make_dir(&root, "packaged", true, JS);
    let mirror = make_dir(&root, "dist-mirror", true, JS);
    assert_eq!(
        resolve_web_static_dir(&[packaged.clone(), mirror]),
        packaged
    );
}

#[test]
fn returns_the_first_candidate_when_nothing_is_built_yet() {
    let root = TempDir::new().unwrap();
    let packaged = make_dir(&root, "packaged", true, None);
    let mirror = make_dir(&root, "dist-mirror", true, None);
    assert_eq!(
        resolve_web_static_dir(&[packaged.clone(), mirror]),
        packaged
    );
}
