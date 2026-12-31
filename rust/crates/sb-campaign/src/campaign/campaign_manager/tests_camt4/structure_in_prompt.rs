//! `src/campaign/structure-in-prompt.test.ts`: the final sprint is told what the tree renders,
//! on every submit.

use std::rc::Rc;

use sb_acceptance::campaign::model::{Campaign, CampaignState};

use super::{CampaignManager, Rig, cell, js, lossy, matches, milestone, write};

/// A project whose one shipped scene draws nothing.
fn empty_game_project(rig: &Rig) {
    write(
        rig.path("ProjectSettings/EditorBuildSettings.asset"),
        "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Lobby.unity\n",
    );
    let asset = |rel: &str, content: &str, guid: &str| {
        write(rig.path(rel), content);
        write(
            rig.path(&format!("{rel}.meta")),
            &format!("fileFormatVersion: 2\nguid: {guid}\n"),
        );
    };
    asset(
        "Assets/Scenes/Lobby.unity",
        "%YAML 1.1\n--- !u!1 &100\nGameObject:\n  m_Name: LobbyCamera\n--- !u!20 &900\nCamera:\n  orthographic: 0\n",
        &format!("5ce5{}", "e5".repeat(14)),
    );
    asset(
        "Assets/Prefabs/Kettle.prefab",
        "%YAML 1.1\n--- !u!1 &7\nGameObject:\n  m_Name: Kettle\n--- !u!212 &8\nSpriteRenderer:\n  m_Sprite: {fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}\n",
        &"1".repeat(32),
    );
    asset("Assets/Art/kettle.png", "pixels", &"2".repeat(32));
}

/// The prompt a sprint carrying `prompt` has once the measurement is attached to it.
fn attach(rig: &Rig, prompt: &str, over: impl FnOnce(&mut Campaign)) -> String {
    attach_with(&CampaignManager::new(rig.options()), rig, prompt, over)
}

fn attach_with(
    manager: &CampaignManager,
    rig: &Rig,
    prompt: &str,
    over: impl FnOnce(&mut Campaign),
) -> String {
    let mut campaign = rig.campaign("c1", CampaignState::Executing);
    campaign.gdd_text = Some(js(""));
    let mut sprint = milestone(r#"{"id":"mcov1","title":"t","status":"pending","attempts":0}"#);
    sprint.spec.prompt = js(prompt);
    campaign.milestones = vec![sprint];
    over(&mut campaign);
    let held = cell(campaign);
    manager
        .attach_structure_measurement(&held, "mcov1")
        .unwrap();
    held.with(|c| lossy(&c.milestones[0].spec.prompt))
}

fn game() -> Rig {
    let rig = Rig::new("project");
    empty_game_project(&rig);
    rig
}

fn blocks(prompt: &str) -> usize {
    prompt.split("<<MEASURED NOW").count() - 1
}

const GDD: &str = "# Glassworks\n## 1. Kilns\nA kiln cools for a full night before it is opened.\n";
const DELIVER: &str = "Sprint 38 — deliver the game.";

#[test]
fn puts_the_measured_refusal_into_the_prompt() {
    let prompt = attach(&game(), DELIVER, |_| {});
    for part in [
        DELIVER,
        "REFUSED:",
        "render NOTHING",
        // The art it must bind, named.
        "Assets/Prefabs/Kettle.prefab",
        // And the entry scene's own emptiness, from the same measurement.
        "1 GameObject",
        // The anti-audit directive rides with it.
        "DO NOT AUDIT",
        "re-audit the landed modules",
        "vault_search",
        "`batch`",
        "unity_generate_audio",
        "unity_bind_sprite",
        "unity_place_prefab",
    ] {
        assert!(prompt.contains(part), "{part}");
    }
}

#[test]
fn sends_the_final_sprint_to_the_sections_of_its_own_gdd_file() {
    let prompt = attach(&game(), DELIVER, |c| {
        c.gdd_path = Some("docs/GlassworksDesign.md".into());
        c.gdd_text = Some(js(GDD));
    });
    assert!(!matches(&prompt, "re-read the (?:whole )?GDD", "i"));
    assert!(
        prompt.contains("read the sections of docs/GlassworksDesign.md your change implements")
    );
    assert!(prompt.contains("re-audit the landed modules"));
    assert!(!prompt.contains("not saved in the project"));
}

#[test]
fn never_sends_a_text_only_campaigns_final_sprint_to_look_for_a_gdd_file() {
    let prompt = attach(&game(), DELIVER, |c| c.gdd_text = Some(js(GDD)));
    assert!(!matches(&prompt, "re-read the (?:whole )?GDD", "i"));
    assert!(!matches(&prompt, "read the (?:GDD )?sections", "i"));
    assert!(prompt.contains("campaign's GDD is not saved in the project, so no file holds it"));
    assert!(prompt.contains("do not look for one"));
    assert!(matches(
        &prompt,
        "build what this prompt states of the GDD",
        "i"
    ));
    assert!(prompt.contains("re-audit the landed modules"));
}

#[test]
fn replaces_the_previous_block_instead_of_stacking_a_stale_one() {
    let rig = game();
    let mut prompt = attach(&rig, "Sprint 38.", |_| {});
    prompt = attach(&rig, &prompt, |_| {});
    prompt = attach(&rig, &prompt, |_| {});
    assert_eq!(blocks(&prompt), 1);
}

#[test]
fn keeps_a_tail_appended_after_the_block_and_re_measures_around_it() {
    let rig = game();
    let first = attach(&rig, "Sprint 38.", |_| {});
    let with_tail = format!("{first}\n\nThe previous attempt ended blocked: provider outage.");
    let second = attach(&rig, &with_tail, |_| {});
    assert!(second.contains("The previous attempt ended blocked: provider outage."));
    assert_eq!(blocks(&second), 1);
}

/// The attached prompt when the measurement says `lines`.
fn attach_measured(prompt: &str, over: impl FnOnce(&mut Campaign), lines: Vec<String>) -> String {
    let rig = game();
    let manager = CampaignManager::new(rig.options());
    *manager.probes.structure.borrow_mut() = Some(Rc::new(move |_| {
        (Some("the scenes render NOTHING".to_owned()), lines.clone())
    }));
    attach_with(&manager, &rig, prompt, over)
}

fn kept(prompt: &str) -> &str {
    prompt
        .split("\n- (measurement trimmed here")
        .next()
        .unwrap()
}

#[test]
fn says_it_trimmed_a_long_measurement_instead_of_capping_it_silently() {
    let lines = vec![format!(
        "unbound: {}",
        "Assets/Prefabs/VeryLongPrefabName.prefab, ".repeat(200)
    )];
    let prompt = attach_measured("Sprint 38.", |_| {}, lines);
    assert!(prompt.contains("measurement trimmed here"));
    // On a line boundary, not mid-word.
    assert!(!kept(&prompt).ends_with("shi"));
}

#[test]
fn keeps_the_art_and_audio_inventory_ahead_of_the_trim() {
    let mut lines: Vec<String> = (0..40)
        .map(|i| format!("scene detail {i}: {}", "x".repeat(90)))
        .collect();
    lines.push(
        "Project art: 268 sprite textures — 153 of the 268 sprite textures are placeholder-grade"
            .to_owned(),
    );
    lines.push("Project audio: 37 clips, 33 distinct by content".to_owned());
    let prompt = attach_measured("Sprint.", |c| c.gdd_text = None, lines);
    assert!(prompt.contains("measurement trimmed here"));
    assert!(prompt.contains("153 of the 268 sprite textures are placeholder-grade"));
    assert!(prompt.contains("Project audio: 37 clips"));
    assert!(prompt.find("Project art").unwrap() < prompt.find("scene detail 0").unwrap());
}

#[test]
fn keeps_whole_lines_when_it_trims_a_multi_line_measurement() {
    let lines = (0..20)
        .map(|n| format!("line {n}: {}", "x".repeat(300)))
        .collect();
    let prompt = attach_measured("Sprint 38.", |_| {}, lines);
    // Every retained line is a WHOLE line: none ends inside the padding run.
    for line in kept(&prompt)
        .split('\n')
        .filter(|l| l.starts_with("- line "))
    {
        assert!(line.ends_with(&"x".repeat(300)));
    }
}

#[test]
fn leaves_the_prompt_alone_when_the_project_cannot_be_measured() {
    let prompt = attach(&Rig::new("project"), "Sprint 38.", |_| {});
    // No Assets/ at all: the check reports it could not measure, and the prompt must not gain a
    // refusal the tree does not support.
    assert!(!prompt.contains("REFUSED:"));
}
