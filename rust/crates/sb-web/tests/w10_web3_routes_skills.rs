//! `src/dashboard/server-skills-routes.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::rc::Rc;

use common::TempDir;
use sb_contracts::AppError;
use sb_contracts::skills::types::{SkillEntry, SkillManifest, SkillStatus, SkillTier};
use sb_web::dashboard::server_skills_routes::handle_skills_routes;
use sb_web::dashboard::server_types::DashboardSkillManager;
use serde_json::{Value, json};
use w10_web3_routes_support::*;

struct Live;

impl DashboardSkillManager for Live {
    fn get_entries(&self) -> Result<Vec<SkillEntry>, AppError> {
        let entry = SkillEntry {
            manifest: SkillManifest {
                name: "unity-build".to_owned(),
                version: "1.0.0".to_owned(),
                ..SkillManifest::default()
            },
            status: SkillStatus::Active,
            tier: SkillTier::Bundled,
            path: "/x".to_owned(),
            gate_reason: None,
            inject_withheld: None,
            body: None,
        };
        Ok(vec![entry])
    }
}

/// The routes, and the config file a write would land in.
fn routes(home: &TempDir) -> (Routes, String) {
    let mut ctx = context();
    ctx.skill_manager = Some(Rc::new(Live));
    ctx.machine = Some(machine(&home.path()));
    (
        Routes::new(handle_skills_routes, ctx),
        home.join("strada/skills.json"),
    )
}

fn written(config: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(config).unwrap()).unwrap()
}

#[test]
fn a_disable_says_it_applies_on_restart_and_the_list_still_says_active() {
    run(async {
        let home = TempDir::new("strada-skills");
        let (routes, config) = routes(&home);
        let answer = routes
            .send("POST", "/api/skills/unity-build/disable", &[], "")
            .await;
        assert!(answer.handled);
        assert_eq!(
            written(&config)["entries"],
            json!({"unity-build": {"enabled": false}})
        );
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(body["success"], true);
        assert_eq!(body["appliesOnRestart"], true);
        assert!(body["message"].as_str().unwrap().contains("restart"));

        let list = routes.get("/api/skills").await;
        assert_eq!(list.json()["skills"][0]["status"], "active");
    });
}

#[test]
fn an_enable_says_it_applies_on_restart_too() {
    run(async {
        let home = TempDir::new("strada-skills");
        let (routes, config) = routes(&home);
        let answer = routes
            .send("POST", "/api/skills/unity-build/enable", &[], "")
            .await;
        assert!(answer.handled);
        assert_eq!(
            written(&config)["entries"],
            json!({"unity-build": {"enabled": true}})
        );
        let body = answer.json();
        assert_eq!(body["success"], true);
        assert_eq!(body["appliesOnRestart"], true);
    });
}

#[test]
fn an_invalid_skill_name_is_400_and_nothing_is_written() {
    run(async {
        let home = TempDir::new("strada-skills");
        let (routes, config) = routes(&home);
        let answer = routes
            .send("POST", "/api/skills/..%2Fetc/disable", &[], "")
            .await;
        assert!(answer.handled);
        assert_eq!(answer.status, 400);
        assert!(!std::path::Path::new(&config).exists());
    });
}
