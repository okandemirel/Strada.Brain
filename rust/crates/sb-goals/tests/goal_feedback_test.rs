//! `goals/goal-feedback.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::goals::types::{
    GoalBlockNode, GoalBlockOutput, GoalTree, build_goal_tree_from_block,
};
use sb_goals::goals::goal_feedback::{
    FeedbackLanguage, FeedbackMilestone, PlanMarkdownOptions, build_goal_narrative_feedback,
    format_goal_plan_markdown,
};

const TURKISH: &str = "Projede neyin bozuk olduğunu bul ve düzelt";

fn make_tree(task: &str) -> GoalTree {
    let node = |id: &str, task: &str, depends_on: &[&str]| GoalBlockNode {
        id: id.into(),
        task: task.into(),
        depends_on: depends_on.iter().map(|d| (*d).into()).collect(),
    };
    let block = GoalBlockOutput {
        is_goal: true,
        estimated_minutes: 15.0,
        nodes: vec![
            node("a", "Projeyi tara ve hataları topla", &[]),
            node("b", "İlgili dosyalarda düzeltmeleri uygula", &["a"]),
            node("c", "Sonucu doğrula", &["b"]),
        ],
    };
    build_goal_tree_from_block(&block, "session-1", &task.into(), None).unwrap()
}

#[test]
fn builds_a_turkish_execution_narrative_for_turkish_prompts() {
    let feedback = build_goal_narrative_feedback(&make_tree(TURKISH), None).unwrap();
    let narrative = feedback.narrative.to_string_lossy();

    assert_eq!(feedback.language, FeedbackLanguage::Tr);
    assert!(narrative.contains("Aşama: plan yürütme"));
    assert!(narrative.contains("Durum: 0/3 adım tamamlandı"));
    assert_eq!(
        feedback.milestone,
        FeedbackMilestone {
            current: 0.0,
            total: 3.0,
            label: "adım"
        }
    );
}

#[test]
fn formats_a_chat_friendly_markdown_plan_without_raw_ascii_tree_artifacts() {
    let markdown = format_goal_plan_markdown(&make_tree(TURKISH), &PlanMarkdownOptions::default())
        .unwrap()
        .to_string_lossy();

    assert!(markdown.contains("**Çalışma Planı**"));
    assert!(markdown.contains("Sıradaki adımlar:"));
    assert!(!markdown.contains("+--"));
    assert!(!markdown.contains("\\--"));
    assert!(!markdown.contains("[ ]"));
}

#[test]
fn falls_back_to_english_when_the_prompt_is_not_turkish() {
    let task = "Find the failing workflow and repair it";
    let feedback = build_goal_narrative_feedback(&make_tree(task), Some(&task.into())).unwrap();
    let narrative = feedback.narrative.to_string_lossy();

    assert_eq!(feedback.language, FeedbackLanguage::En);
    assert!(narrative.contains("Stage: plan execution"));
    assert!(narrative.contains("Status: 0/3 steps complete"));
    assert_eq!(feedback.milestone.label, "steps");
}
