//! A folder spelled `assets/` where the project holds `Assets/`. The original's answer is the
//! file system's: this one is what it says where names differ by case (recorded on Linux).

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_unity::agents::tools::unity::sprite_generate::{GeneratorOptions, SpriteGenerateTool};

#[test]
fn a_lower_case_assets_folder_is_outside_assets() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.join("Assets")).unwrap();
    let tool = SpriteGenerateTool::new(GeneratorOptions {
        local_available: Rc::new(|_| false),
        runner: None,
        spec_for: None,
        device: None,
    });
    let input = json::parse(r#"{"name":"Flag","path":"assets/lower","size":16}"#).unwrap();
    let Value::Object(ref input) = input else {
        panic!("no object")
    };
    let input = input.clone();
    let context = ToolContext {
        project_path: dir.path(),
        ..ToolContext::default()
    };
    let out = sb_rt::run(async move { tool.execute(input, context).await })
        .unwrap()
        .unwrap();
    assert_eq!(out.is_error, Some(true));
    assert_eq!(
        out.content.to_string_lossy(),
        "Error: path \"assets/lower\" resolves outside Assets/ (../assets/lower/Flag.png) — Unity \
         would never import it."
    );
}
