//! W12-APP2: a shipped skill is known by its folder under the bundled folder; the package holds
//! its `SKILL.md` and no entry file.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::{TempDir, helper};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::{
    DiscoverOptions, LoaderWorld, discover_skills, load_skill_tools,
};
use sb_nodehost::helper::{Helper, NodeToolModuleImporter};
use sb_sqlite::Db;

fn loader(helper: &Helper, bundled: &str) -> LoaderWorld {
    let env = ProcessEnv::from_entries(Vec::new());
    LoaderWorld {
        world: World {
            host: EnvHost::system(env.clone()),
            env: env.clone(),
            db: Db::spawn().unwrap(),
        },
        bundled_dir: bundled.to_owned(),
        importer: Rc::new(NodeToolModuleImporter::new(
            helper.clone(),
            bundled,
            EnvHost::system(env),
        )),
    }
}

/// Loads every skill under `bundled` and answers `name tool...` for each.
async fn loaded(helper: &Helper, bundled: &str) -> Vec<String> {
    let loader = loader(helper, bundled);
    let mut found = Vec::new();
    for skill in discover_skills(loader.clone(), None, None, DiscoverOptions::default()).await {
        if !skill.path.starts_with(bundled) {
            continue;
        }
        let name = skill.manifest.name.clone();
        let tools = load_skill_tools(loader.clone(), skill).await.unwrap();
        let tools: Vec<String> = tools.iter().map(|t| t.name().to_owned()).collect();
        found.push(format!("{name}: {}", tools.join(" ")));
    }
    found.sort();
    found
}

const SHIPPED: [&str; 7] = [
    "file-utils",
    "github-utils",
    "hello-world",
    "json-utils",
    "system-info",
    "unity-helpers",
    "web-search",
];

#[test]
fn the_shipped_skills_load_from_their_skill_files_alone() {
    let temp = TempDir::new("w12-shipped");
    let shipped = sb_js::path::join(&[env!("CARGO_MANIFEST_DIR"), "../sb-extensions/bundled"]);
    for name in SHIPPED {
        let text = std::fs::read_to_string(format!("{shipped}/{name}/SKILL.md")).unwrap();
        temp.write(&format!("bundled/{name}/SKILL.md"), &text);
    }
    let bundled = temp.dir("bundled");
    sb_rt::run(async move {
        let helper = helper();
        let found = loaded(&helper, &bundled).await;
        assert_eq!(found.len(), SHIPPED.len(), "{found:?}");
        for (name, line) in SHIPPED.iter().zip(&found) {
            let tools = line.strip_prefix(&format!("{name}: ")).unwrap();
            assert!(tools.starts_with(&format!("skill_{name}_")), "{line}");
        }
        assert_eq!(helper.pid(), None);
    })
    .unwrap();
}

/// A folder that is not a shipped skill's needs an entry file as every skill does.
#[test]
fn another_folder_under_the_bundled_one_is_loaded_from_its_entry_file() {
    let temp = TempDir::new("w12-other");
    let manifest =
        |name: &str| format!("---\nname: {name}\nversion: 1.0.0\ndescription: d\n---\nbody\n");
    temp.write("bundled/bare/SKILL.md", &manifest("bare"));
    temp.write("bundled/own/SKILL.md", &manifest("own"));
    temp.write(
        "bundled/own/index.js",
        "export default [{ name: 't', description: 't', inputSchema: {}, execute: async () => ({ content: '' }) }];\n",
    );
    let bundled = temp.dir("bundled");
    sb_rt::run(async move {
        let helper = helper();
        assert_eq!(
            loaded(&helper, &bundled).await,
            ["bare: ", "own: skill_own_t"]
        );
        assert!(helper.pid().is_some());
    })
    .unwrap();
}
