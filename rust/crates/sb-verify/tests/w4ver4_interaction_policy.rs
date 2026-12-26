//! `src/agents/autonomy/interaction-policy.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_verify::agents::autonomy::interaction_policy::*;

const EARLY: &str = "review the plan before any writes";
const ASKED: &str = "user explicitly asked to review a plan first";

fn js(text: &str) -> JsString {
    text.into()
}

fn parked(reason: &str, plan: Option<&str>) -> InteractionPolicyStateMachine {
    let mut policy = InteractionPolicyStateMachine::new();
    require(&mut policy, reason, plan, "user-a");
    policy
}

fn require(policy: &mut InteractionPolicyStateMachine, reason: &str, plan: Option<&str>, by: &str) {
    let plan = plan.map(js);
    policy.require_plan_review("chat-1", &js(reason), plan.as_ref(), by);
}

fn note(
    policy: &mut InteractionPolicyStateMachine,
    text: &str,
    sender: &str,
) -> Option<InteractionGateState> {
    policy
        .note_user_message("chat-1", &js(text), sender)
        .unwrap()
}

fn block(reason: &str) -> Option<InteractionWriteBlock> {
    Some(InteractionWriteBlock {
        kind: PLAN_REVIEW_REQUIRED,
        reason: js(reason),
    })
}

#[test]
fn blocks_write_operations_while_explicit_plan_review_is_pending() {
    let policy = parked(ASKED, None);
    assert_eq!(policy.get_write_block("chat-1", true), block(ASKED));
    assert_eq!(policy.get_write_block("chat-1", false), None);
}

#[test]
fn clears_a_pending_plan_review_gate_after_an_approval_like_user_message() {
    let mut policy = parked(EARLY, None);
    let cleared = note(&mut policy, "tamam, proceed", "user-a").unwrap();
    assert_eq!(cleared.kind, PLAN_REVIEW_REQUIRED);
    assert_eq!(cleared.reason, js(EARLY));
    assert!(policy.get("chat-1").is_none());
    assert_eq!(policy.get_write_block("chat-1", true), None);
}

#[test]
fn keeps_the_gate_for_replies_that_only_start_with_an_approval_word() {
    for text in [
        "ok but don't touch the save system yet, change step 3 first",
        "Continue reviewing — no writes yet",
        "yes? what does step 2 do",
        "tamam değil, planı değiştir",
        "go ahead with step 1 only",
        "devam etme",
        "approve after you swap steps 2 and 3",
    ] {
        let mut policy = parked(EARLY, None);
        assert!(note(&mut policy, text, "user-a").is_none(), "{text}");
        assert!(policy.get_write_block("chat-1", true).is_some(), "{text}");
    }
}

#[test]
fn still_clears_the_gate_on_short_unconditional_approvals() {
    for text in [
        "ok",
        "Yes, go ahead",
        "Approve",
        "looks good!",
        "LGTM, ship it",
        "tamam devam et",
        "Evet, onaylıyorum.",
        "sounds good, please proceed",
    ] {
        let mut policy = parked(EARLY, None);
        assert!(note(&mut policy, text, "user-a").is_some(), "{text}");
        assert!(policy.get_write_block("chat-1", true).is_none(), "{text}");
    }
}

#[test]
fn retains_the_latest_concrete_plan_text_for_deferred_plan_review_surfacing() {
    let plan = "Plan: Inspect the failing path\n\nSteps:\n1. Read the logs\n2. Patch the bug";
    let mut policy = parked(ASKED, Some(plan));
    require(&mut policy, ASKED, None, "user-a");
    let gate = policy.get("chat-1").unwrap();
    assert_eq!(gate.kind, PLAN_REVIEW_REQUIRED);
    assert_eq!(gate.plan_text, Some(js(plan)));
}

#[test]
fn takes_the_callers_write_verdict_instead_of_re_deriving_it_from_the_static_allowlist() {
    // The original also passes a tool name where the verdict goes and expects no block; the
    // port's parameter is a bool, so that call cannot be written.
    let policy = parked(ASKED, None);
    assert_eq!(policy.get_write_block("chat-1", true), block(ASKED));
}

#[test]
fn only_the_user_who_asked_for_the_plan_can_approve_it() {
    let mut policy = parked(EARLY, Some("Plan: rename the module"));
    assert!(note(&mut policy, "ok", "user-b").is_none());
    assert!(note(&mut policy, "Yes, go ahead", "user-b").is_none());
    assert!(policy.get_write_block("chat-1", true).is_some());

    assert_eq!(
        note(&mut policy, "ok", "user-a").unwrap().requested_by,
        "user-a"
    );
    assert!(policy.get_write_block("chat-1", true).is_none());
}

#[test]
fn a_re_parked_plan_keeps_its_latest_requester() {
    let mut policy = parked(EARLY, Some("Plan A"));
    require(&mut policy, EARLY, Some("Plan B"), "user-b");
    assert!(note(&mut policy, "approve", "user-a").is_none());
    assert!(note(&mut policy, "approve", "user-b").is_some());
}
