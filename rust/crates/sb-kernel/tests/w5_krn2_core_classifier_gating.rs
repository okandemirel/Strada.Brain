//! `agent-core/routing/task-classifier-gating.test.ts`.

use sb_contracts::agent_core::routing::routing_types::TaskComplexity;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;

fn complexity(prompt: &str) -> TaskComplexity {
    TaskClassifier::new().classify(prompt).complexity
}

#[test]
fn calls_a_length_character_request_expected() {
    for (expected, length, seed) in [
        (TaskComplexity::Trivial, 10, "hi"),
        (TaskComplexity::Simple, 40, "fix the build"),
        (TaskComplexity::Moderate, 100, "add a service"),
        (TaskComplexity::Complex, 200, "add a service"),
    ] {
        // ASCII, so bytes are the original's characters.
        let padded = format!("{seed}{}", " thoroughly".repeat(40));
        let prompt: String = padded.chars().take(length).collect();
        assert_eq!(sb_js::len16(sb_js::trim(&prompt)), length);
        assert_eq!(complexity(&prompt), expected, "{length}");
    }
}

#[test]
fn draws_the_complex_boundary_at_120_characters() {
    assert_eq!(complexity(&"a".repeat(119)), TaskComplexity::Moderate);
    assert_eq!(complexity(&"a".repeat(120)), TaskComplexity::Complex);
}

#[test]
fn is_blind_to_how_many_things_the_request_actually_names() {
    assert_ne!(
        complexity("fix `A.cs`, `B.cs` and `C.cs`"),
        TaskComplexity::Complex
    );
    assert_eq!(complexity(&"a".repeat(200)), TaskComplexity::Complex);
}
