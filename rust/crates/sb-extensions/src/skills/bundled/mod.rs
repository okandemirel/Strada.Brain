//! `src/skills/bundled/`: the skills that ship with Strada. Their `SKILL.md` files are in the
//! crate's `bundled` folder, unchanged.

pub(crate) mod common;
pub mod file_utils;
pub mod github_utils;
pub mod hello_world;
pub mod json_utils;
pub mod system_info;
pub mod unity_helpers;
pub mod web_search;

/// The folders of the shipped skills. Their tools are the Rust ones, so they hold no entry file.
const FOLDERS: [&str; 7] = [
    "file-utils",
    "github-utils",
    "hello-world",
    "json-utils",
    "system-info",
    "unity-helpers",
    "web-search",
];

/// The name of the shipped skill whose folder under `bundled_dir` is `folder`.
pub fn shipped_name(bundled_dir: &str, folder: &str) -> Option<&'static str> {
    if sb_js::path::dirname(folder) != sb_js::path::join(&[bundled_dir]) {
        return None;
    }
    let name = sb_js::path::basename(folder);
    FOLDERS.into_iter().find(|shipped| *shipped == name)
}
