//! `agent-core/routing/task-classifier.ts`: the type, complexity and criticality of a prompt or
//! a tool call, by heuristics.

use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_js::{Regex, len16, trim};

/// Type patterns: English keywords only as hints, in the order they are tried.
const TYPE_PATTERNS: [(&str, TaskType); 6] = [
    (
        r"\b(analyze|explain|describe|what\s+is|how\s+does)\b",
        TaskType::Analysis,
    ),
    (r"\b(review|check|audit|inspect)\b", TaskType::CodeReview),
    (
        r"\b(fix|debug|error|fail|broken)\b|CS\d{4}",
        TaskType::Debugging,
    ),
    (
        r"\b(refactor|restructure|reorganize|clean\s*up)\b",
        TaskType::Refactoring,
    ),
    (r"\b(plan|architect|design|structure)\b", TaskType::Planning),
    (
        r"\b(create|write|add|implement|build)\b",
        TaskType::CodeGeneration,
    ),
];

const DESTRUCTIVE_TOOLS: [&str; 4] = [
    "file_delete",
    "file_delete_directory",
    "shell_exec",
    "git_push",
];
const WRITE_TOOLS: [&str; 3] = ["file_write", "file_edit", "file_create"];
const READ_TOOLS: [&str; 4] = ["file_read", "file_list", "dotnet_build", "dotnet_test"];

/// A literal pattern's answer. It fails only where V8's backtracking stack would run out, which
/// none of these patterns can.
fn matches(source: &str, flags: &str, text: &str) -> bool {
    Regex::new(source, flags)
        .and_then(|mut pattern| pattern.test(text))
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TaskClassifier;

impl TaskClassifier {
    pub fn new() -> Self {
        Self
    }

    /// Classifies a user prompt.
    pub fn classify(&self, prompt: &str) -> TaskClassification {
        let r#type = detect_type(prompt);
        let complexity = detect_complexity(prompt);
        TaskClassification {
            r#type,
            complexity,
            criticality: detect_criticality(r#type, complexity),
        }
    }

    /// Classifies a tool call by the tool's name.
    pub fn classify_tool_call(&self, tool_name: &str) -> TaskClassification {
        let (r#type, complexity, criticality) = if DESTRUCTIVE_TOOLS.contains(&tool_name) {
            (
                TaskType::DestructiveOperation,
                TaskComplexity::Moderate,
                TaskCriticality::Critical,
            )
        } else if WRITE_TOOLS.contains(&tool_name) {
            (
                TaskType::CodeGeneration,
                TaskComplexity::Moderate,
                TaskCriticality::Medium,
            )
        } else if READ_TOOLS.contains(&tool_name) {
            (
                TaskType::Analysis,
                TaskComplexity::Simple,
                TaskCriticality::Low,
            )
        } else {
            (
                TaskType::CodeGeneration,
                TaskComplexity::Moderate,
                TaskCriticality::Medium,
            )
        };
        TaskClassification {
            r#type,
            complexity,
            criticality,
        }
    }
}

fn detect_type(prompt: &str) -> TaskType {
    let trimmed = trim(prompt);
    // Trivially short messages are conversational, in any language.
    if len16(trimmed) < 20 {
        return TaskType::Conversational;
    }
    // A short prompt ending with a question mark is a simple question, in any language.
    if len16(trimmed) < 60 && matches(r"[?？؟]$", "", trimmed) {
        return TaskType::SimpleQuestion;
    }
    TYPE_PATTERNS
        .iter()
        .find(|(source, _)| matches(source, "i", trimmed))
        .map_or(TaskType::CodeGeneration, |(_, found)| *found)
}

/// Length tiers: the only input to whether a request takes the supervisor path.
fn detect_complexity(prompt: &str) -> TaskComplexity {
    match len16(trim(prompt)) {
        0..20 => TaskComplexity::Trivial,
        20..60 => TaskComplexity::Simple,
        60..120 => TaskComplexity::Moderate,
        _ => TaskComplexity::Complex,
    }
}

fn detect_criticality(r#type: TaskType, complexity: TaskComplexity) -> TaskCriticality {
    match r#type {
        TaskType::DestructiveOperation => TaskCriticality::Critical,
        TaskType::Planning if complexity == TaskComplexity::Complex => TaskCriticality::High,
        TaskType::Conversational => TaskCriticality::Low,
        TaskType::SimpleQuestion if complexity == TaskComplexity::Trivial => TaskCriticality::Low,
        _ => TaskCriticality::Medium,
    }
}
