//! `src/agents/tools/list-directory-miss.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::text;
use misc_support::{Reply, call, context, project, write};
use sb_tools::agents::tools::search::ListDirectoryTool;

fn list(path: &str) -> Reply {
    let (_dir, root) = project();
    write(&root, "Assets/Modules/ApiaryModule/Apiary.asmdef", "{}");
    std::fs::create_dir_all(format!("{root}/Assets/Modules/ApiaryModule/Scripts")).unwrap();
    let context = context(&root);
    let path = path.to_owned();
    sb_rt::run(async move { call(&ListDirectoryTool, vec![("path", text(path))], context).await })
        .unwrap()
}

#[test]
fn repeats_the_path_back_and_names_what_the_parent_holds() {
    let result = list("Assets/Modules/ApiaryModule/Hives");
    assert!(result.failed());
    // Without the path, the caller cannot tell which of its guesses missed.
    assert!(result.content.contains("Assets/Modules/ApiaryModule/Hives"));
    assert!(result.content.contains("Scripts"));
}

#[test]
fn still_lists_a_directory_that_exists() {
    let result = list("Assets/Modules/ApiaryModule");
    assert!(!result.failed());
    assert!(result.content.contains("Apiary.asmdef"));
}
