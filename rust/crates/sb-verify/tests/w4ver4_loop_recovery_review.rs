//! `src/agents/autonomy/loop-recovery-review.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_verify::agents::autonomy::loop_recovery_review::*;

#[test]
fn system_prompt_requires_blocked_as_absolute_last_resort() {
    assert!(LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT.contains("absolute last resort"));
    assert!(LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT.contains("daemon or autonomous mode"));
}

#[test]
fn includes_daemon_mode_info_when_opts_provided() {
    let brief = LoopRecoveryBrief {
        fingerprint: "test".into(),
        latest_reason: None,
        verifier_summary: None,
        required_actions: Vec::new(),
        recent_tool_summaries: Vec::new(),
        touched_files: Vec::new(),
        recent_user_facing_progress: Vec::new(),
        recovery_episode: 1.0,
        available_delegations: Vec::new(),
    };
    let result = build_loop_recovery_review_request(
        &brief,
        Some(&LoopRecoveryReviewOptions {
            daemon_mode: true,
            max_recovery_episodes: Some(10.0),
        }),
    )
    .to_string_lossy();
    assert!(result.contains("Daemon/autonomous mode: YES"));
    assert!(result.contains("Max recovery episodes: 10"));
}
