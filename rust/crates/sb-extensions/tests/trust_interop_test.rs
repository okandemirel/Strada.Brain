//! `trusted-skills.db` and the content hash between the original in Node and the port, both ways.
//! Needs `node` and the repository's `node_modules`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::process::Command;

use common::{Sandbox, file_url, repo};
use sb_extensions::skills::skill_trust as trust;
use sb_js::json::{self, Value};

/// The driver with the sandbox's app home, a throwaway home and no network.
fn node(sandbox: &Sandbox, args: &[&str]) -> Value {
    let repository = repo();
    let output = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(file_url(&format!(
            "{repository}/rust/crates/sb-replay/node/sandbox.mjs"
        )))
        .arg(Path::new(&repository).join("rust/fixtures/sb-extensions/W7-EXT1/driver.ts"))
        .args(args)
        .current_dir(&repository)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        // Node on Windows seeds its random generator through `SystemRoot`, or it aborts.
        .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
        .env("HOME", format!("{}/home", sandbox.t))
        .env("USERPROFILE", format!("{}/home", sandbox.t))
        .env("STRADA_HOME", format!("{}/home", sandbox.t))
        .env("TMPDIR", &sandbox.t)
        .env("TSX_DISABLE_CACHE", "1")
        .output()
        .expect("node is needed to run the original beside the port");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    json::parse(stdout.lines().last().unwrap()).unwrap()
}

#[test]
fn a_record_either_side_writes_is_read_by_the_other() {
    let files = json::parse(
        r#"[["home",null],
            ["ws/skills/theirs/SKILL.md","---\nname: theirs\n---\n"],
            ["ws/skills/theirs/index.js","export const tools = [];\n"],
            ["ws/skills/theirs/ä/𝒳.txt","é"],
            ["ws/skills/ours/SKILL.md","---\nname: ours\n---\n"],
            ["ws/skills/ours/index.js","export const tools = [];\n"],
            ["ws/skills/ours/a-b","1"],["ws/skills/ours/a/b","2"],["ws/skills/ours/B","3"]]"#,
    )
    .unwrap();
    let sandbox = Sandbox::new(&files);
    let ws = format!("{}/ws", sandbox.t);
    let theirs = format!("{ws}/skills/theirs");
    let ours = format!("{ws}/skills/ours");

    let their_sha = node(&sandbox, &["approve", &ws, &theirs]);
    let world = sandbox.world.clone();
    let (project, dir) = (ws.clone(), theirs.clone());
    let their_dir = ours.clone();
    let (verdict, approved, listed) = sb_rt::run(async move {
        let verdict = trust::assess_workspace_skill_trust(
            world.clone(),
            project.clone(),
            dir,
            "theirs".into(),
            None,
        )
        .await
        .unwrap();
        let approved =
            trust::approve_workspace_skill(world.clone(), project.clone(), their_dir, None)
                .await
                .unwrap();
        let id = trust::project_identity(project).await;
        let store = trust::open_skill_trust_store(&world, trust::SkillTrustStoreOptions::default())
            .unwrap();
        let listed: Vec<(String, String)> = store
            .list(&id)
            .unwrap()
            .into_iter()
            .map(|row| (row.skill_key, row.record.sha256))
            .collect();
        store.close().unwrap();
        (verdict, approved, listed)
    })
    .unwrap();

    // The port trusts what the original approved, at the same hash.
    assert!(verdict.trusted, "{:?}", verdict.reason);
    assert_eq!(
        verdict.sha256.as_deref().map(Value::from),
        Some(their_sha.clone())
    );
    assert_eq!(listed.len(), 2);

    // The original trusts what the port approved, at the same hash.
    let assessed = node(&sandbox, &["assess", &ws, &ours, "ours"]);
    assert_eq!(assessed.get("trusted"), Some(&Value::Bool(true)));
    assert_eq!(
        assessed.get("sha256"),
        Some(&Value::from(approved.sha256.as_str()))
    );
    let rows = node(&sandbox, &["rows", &ws]);
    let rows: Vec<Value> = rows.as_array().unwrap().to_vec();
    assert_eq!(rows.len(), 2);
}
