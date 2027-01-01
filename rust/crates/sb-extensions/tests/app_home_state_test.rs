//! `src/common/app-home-state.test.ts`: the state the runtime keeps per user follows the app home,
//! and an install that kept it in `~/.strada` does not lose it when the app home is elsewhere.
//!
//! The Unity link (`agents/tools/unity/asset-store-cloud.ts`) and the clone cache
//! (`intelligence/strada-api-sync.ts`) are not ported: [`LaterState`] stands for them, so their
//! assertions here show only what the resolver gives those names, not where those modules look.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::rc::Rc;

use common::Sandbox;
use sb_contracts::skills::types::SkillTier;
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_config::{read_skill_config, set_skill_enabled};
use sb_extensions::skills::skill_loader::{
    DiscoverOptions, LoaderWorld, ToolModule, ToolModuleImporter, discover_skills,
};
use sb_extensions::skills::skill_trust::{legacy_trusted_skills_json_path, trusted_skills_db_path};
use sb_js::json::{self, Value};
use sb_rt::Task;

trait LaterState {
    fn unity_link_file_path(&self) -> String;
    fn strada_git_cache_root(&self) -> String;
}

struct Stand(World);

impl LaterState for Stand {
    fn unity_link_file_path(&self) -> String {
        self.0.strada_home_entry("unity-asset-store.json")
    }
    fn strada_git_cache_root(&self) -> String {
        self.0.strada_home_entry("framework-cache")
    }
}

struct NoImport;

impl ToolModuleImporter for NoImport {
    fn import(&self, entry_path: &str, _nonce: u64) -> Task<Result<ToolModule, SkillError>> {
        panic!("nothing is imported: {entry_path}")
    }
}

struct Homes {
    sandbox: Sandbox,
    home: String,
    app_home: String,
}

impl Homes {
    fn new() -> Self {
        let sandbox = Sandbox::new(&json::parse("[]").unwrap());
        let home = format!("{}/home", sandbox.t);
        let app_home = format!("{}/app-home", sandbox.t);
        std::fs::create_dir(&home).unwrap();
        sandbox.world.env.set("HOME", &home);
        sandbox.world.env.set("USERPROFILE", &home);
        sandbox.world.env.set("STRADA_HOME", &app_home);
        Homes {
            sandbox,
            home,
            app_home,
        }
    }

    fn world(&self) -> World {
        self.sandbox.world.clone()
    }

    fn set_enabled(&self, name: &str, enabled: bool) {
        let (world, name) = (self.world(), name.to_owned());
        sb_rt::run(async move { set_skill_enabled(world, name, enabled).await.unwrap() }).unwrap();
    }

    fn managed_skill_paths(&self) -> Vec<String> {
        let loader = LoaderWorld {
            world: self.world(),
            bundled_dir: format!("{}/no-bundled", self.sandbox.t),
            importer: Rc::new(NoImport),
        };
        sb_rt::run(async move {
            discover_skills(loader, None, None, DiscoverOptions::default())
                .await
                .into_iter()
                .filter(|s| s.tier == SkillTier::Managed)
                .map(|s| s.path)
                .collect::<Vec<_>>()
        })
        .unwrap()
    }
}

fn write_managed_skill(dir: &str, name: &str) -> String {
    // As discovery names it, with the system's separator.
    let skill_dir = sb_js::path::join(&[dir, name]);
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        format!("{skill_dir}/SKILL.md"),
        format!("---\nname: {name}\nversion: 1.0.0\ndescription: probe\n---\n"),
    )
    .unwrap();
    skill_dir
}

fn entries(path: &str) -> Value {
    json::parse(&std::fs::read_to_string(path).unwrap())
        .unwrap()
        .get("entries")
        .cloned()
        .unwrap()
}

#[test]
fn skills_json() {
    let h = Homes::new();
    h.set_enabled("probe", false);
    assert_eq!(
        entries(&format!("{}/skills.json", h.app_home)),
        json::parse(r#"{"probe":{"enabled":false}}"#).unwrap()
    );
    assert!(
        !Path::new(&format!("{}/.strada", h.home)).exists(),
        "wrote under the user's home"
    );
}

#[test]
fn installed_skills_their_approvals_the_unity_link_and_the_clone_cache() {
    let h = Homes::new();
    let (world, app) = (h.world(), h.app_home.clone());
    // Joined as the product joins them, with the system's separator.
    let at = |rel: &str| sb_js::path::join(&[&app, rel]);
    assert_eq!(trusted_skills_db_path(&world), at("trusted-skills.db"));
    assert_eq!(
        legacy_trusted_skills_json_path(&world),
        at("trusted-skills.json")
    );
    let later = Stand(world);
    assert_eq!(later.unity_link_file_path(), at("unity-asset-store.json"));
    assert_eq!(later.strada_git_cache_root(), at("framework-cache"));
    let installed = write_managed_skill(&at("skills"), "fresh-skill");
    assert_eq!(h.managed_skill_paths(), [installed]);
}

#[test]
fn a_skill_disabled_in_the_old_skills_json_stays_disabled_and_a_toggle_keeps_it() {
    let h = Homes::new();
    let legacy = format!("{}/.strada/skills.json", h.home);
    std::fs::create_dir(format!("{}/.strada", h.home)).unwrap();
    std::fs::write(&legacy, r#"{"entries":{"banned":{"enabled":false}}}"#).unwrap();

    let world = h.world();
    let config = sb_rt::run(read_skill_config(world)).unwrap();
    let read: Vec<(&str, bool)> = config
        .entries
        .iter()
        .map(|(n, e)| (n.as_str(), e.enabled))
        .collect();
    assert_eq!(read, [("banned", false)]);
    h.set_enabled("other", true);

    assert_eq!(
        entries(&legacy),
        json::parse(r#"{"banned":{"enabled":false},"other":{"enabled":true}}"#).unwrap()
    );
    assert!(
        !Path::new(&format!("{}/skills.json", h.app_home)).exists(),
        "split into a second skills.json"
    );
}

#[test]
fn installed_skills_their_approvals_and_the_unity_link_are_found_where_they_are() {
    let h = Homes::new();
    let legacy = sb_js::path::join(&[&h.home, ".strada"]);
    let installed = write_managed_skill(&format!("{legacy}/skills"), "old-skill");
    std::fs::write(format!("{legacy}/trusted-skills.db"), "").unwrap();
    std::fs::write(format!("{legacy}/unity-asset-store.json"), "{}").unwrap();

    assert_eq!(h.managed_skill_paths(), [installed]);
    assert_eq!(
        trusted_skills_db_path(&h.world()),
        sb_js::path::join(&[&legacy, "trusted-skills.db"])
    );
    assert_eq!(
        Stand(h.world()).unity_link_file_path(),
        sb_js::path::join(&[&legacy, "unity-asset-store.json"])
    );
}
