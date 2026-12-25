//! `agents/skill-knowledge-selection.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::skills::types::{SkillEntry, SkillInject, SkillManifest, SkillStatus, SkillTier};
use sb_js::JsString;
use sb_learning::agents::skill_knowledge_selection::*;

fn skill(name: &str, body: &str) -> SkillEntry {
    SkillEntry {
        manifest: SkillManifest {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            description: name.into(),
            ..Default::default()
        },
        status: SkillStatus::Active,
        tier: SkillTier::Workspace,
        path: String::new(),
        gate_reason: None,
        inject_withheld: None,
        body: Some(body.into()),
    }
}

fn select(entry: &SkillEntry, prompt: &str) -> SkillKnowledgeSelection<SkillEntry> {
    select_skill_knowledge(std::slice::from_ref(entry), &prompt.into())
}

#[test]
fn withholds_an_active_skill_the_prompt_never_names_and_says_which_and_how_big() {
    let body = format!("{:x<4271}", "## Notes: SwarmTimer retry order …");
    let stale = skill("swarm-timer-notes", &body);
    let found = select(&stale, "Paint the apiary signboards the GDD lists.");
    assert!(found.included.is_empty());
    assert_eq!(
        found.withheld,
        [Withheld {
            name: "swarm-timer-notes".to_owned(),
            chars: 4271.0
        }]
    );
}

#[test]
fn includes_a_skill_the_prompt_names_case_insensitively() {
    let plan = skill("queen-rearing-plan", "# Queen rearing");
    let found = select(&plan, "Follow Queen-Rearing-Plan for the spring split.");
    assert_eq!(found.included, [plan]);
}

#[test]
fn includes_a_skill_when_one_of_its_declared_triggers_appears_in_the_prompt() {
    let mut plan = skill("hive-inspection-checklist", "steps");
    plan.manifest.triggers = Some(vec!["Brood Census".into(), "frame audit".into()]);
    assert_eq!(
        select(&plan, "Take the brood census at dusk.").included,
        [plan.clone()]
    );
    assert!(select(&plan, "Draw the bee sprites.").included.is_empty());
}

#[test]
fn includes_a_skill_that_says_inject_always_regardless_of_the_prompt() {
    let mut rules = skill("house-rules", "never patch the game");
    rules.manifest.inject = Some(SkillInject::Always);
    assert_eq!(select(&rules, "anything").included, [rules]);
}

#[test]
fn ignores_skills_that_are_not_active_or_have_no_body() {
    let mut gated = skill("gated", "body");
    gated.status = SkillStatus::Gated;
    let mut empty = skill("empty", "");
    empty.body = None;
    let found = select_skill_knowledge(&[gated, empty], &"gated empty".into());
    assert!(found.included.is_empty());
    assert!(found.withheld.is_empty());
}

#[test]
fn passes_a_short_memory_through_untouched_and_cuts_a_long_one_with_a_note_that_says_how_much_is_left()
 {
    let short = JsString::from("short");
    assert_eq!(clamp_memory_entry(&short, MAX_MEMORY_ENTRY_CHARS), short);
    let max = MAX_MEMORY_ENTRY_CHARS as usize;
    let long = JsString::from("m".repeat(max + 900));
    let out = clamp_memory_entry(&long, MAX_MEMORY_ENTRY_CHARS).to_string_lossy();
    assert!(out.starts_with(&"m".repeat(max)));
    assert!(out.contains("… (900 more chars in memory)"));
    assert!(out.encode_utf16().count() < long.len());
}

// Only the clamp half: `memoryDedupKey` belongs to the context builder, which is not ported.
#[test]
fn keys_on_the_clamped_text_when_the_entry_was_cut_on_the_entry_when_it_was_shown_whole() {
    let long = JsString::from("decision: ".repeat(300));
    let shown = clamp_memory_entry(&long, MAX_MEMORY_ENTRY_CHARS);
    assert!(shown.len() < long.len());
    let short = JsString::from("decision: ship the swarm-alarm module first");
    assert_eq!(clamp_memory_entry(&short, MAX_MEMORY_ENTRY_CHARS), short);
}
