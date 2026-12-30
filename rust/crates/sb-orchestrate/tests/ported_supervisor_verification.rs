//! `src/supervisor/__tests__/supervisor-verification.test.ts`.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use sb_contracts::AppError;
use sb_goals::supervisor::supervisor_types::{Unanswered, Verdict, VerificationVerdict};
use sb_js::JsString;
use sb_orchestrate::supervisor::supervisor_verification::{
    create_supervisor_node_verifier, parse_supervisor_verification_verdict,
};
use sup1_support::verifier::*;
use sup1_support::*;

fn parse(text: Option<&str>, provider: &str) -> VerificationVerdict {
    let text = text.map(JsString::from);
    parse_supervisor_verification_verdict(text.as_ref(), provider)
}

fn issues(verdict: &VerificationVerdict) -> Vec<String> {
    let issues = verdict.issues.clone().unwrap_or_default();
    issues.iter().map(JsString::to_string_lossy).collect()
}

fn plain(verdict: Verdict, said: Option<&str>, provider: &str) -> VerificationVerdict {
    VerificationVerdict {
        verdict,
        issues: said.map(|s| vec![js(s)]),
        verifier_provider: provider.to_string(),
        independent: None,
        unanswered: None,
    }
}

#[test]
fn parses_strict_json_verdicts() {
    let verdict = parse(
        Some(r#"{"verdict":"reject","issues":["Missing tests"]}"#),
        "deepseek",
    );
    assert_eq!(
        verdict,
        plain(Verdict::Reject, Some("Missing tests"), "deepseek")
    );
}

#[test]
fn names_an_unterminated_reasoning_block_instead_of_quoting_it_as_a_finding() {
    let leaked = "<reasoning>\nHere's a thinking process:\n\n1.  **Analyze User Input:**\n   - User is a verification agent";
    let verdict = parse(Some(leaked), "opencode");
    // Nobody reviewed the node, so it is not a flag.
    assert_eq!(verdict.verdict, Verdict::Skipped);
    assert_eq!(verdict.unanswered, Some(Unanswered::ReasoningOnly));
    let first = &issues(&verdict)[0];
    assert!(first.contains("Verifier produced no verdict"));
    assert!(first.contains("unterminated reasoning block"));
    assert!(!first.contains("thinking process"));
}

#[test]
fn an_empty_reply_is_not_a_review_skipped_with_the_reason_kept() {
    for reply in [None, Some(""), Some("   \n")] {
        let verdict = parse(reply, "opencode");
        assert_eq!(verdict.verdict, Verdict::Skipped);
        assert_eq!(verdict.unanswered, Some(Unanswered::Empty));
        assert_eq!(issues(&verdict), ["Verifier returned an empty review."]);
        assert_eq!(verdict.verifier_provider, "opencode");
    }
}

#[test]
fn a_closed_reasoning_block_with_nothing_after_it_is_no_review_not_a_flag_quoting_nothing() {
    let verdict = parse(
        Some("<think>\nchecking the handler first\n</think>\n"),
        "opencode",
    );
    assert_eq!(verdict.verdict, Verdict::Skipped);
    assert_eq!(verdict.unanswered, Some(Unanswered::ReasoningOnly));
    assert_eq!(verdict.verifier_provider, "opencode");
    assert!(issues(&verdict)[0].contains("Verifier produced no verdict"));
    assert!(!issues(&verdict)[0].contains("checking the handler"));
}

#[test]
fn still_finds_the_verdict_after_a_terminated_reasoning_block() {
    let text = "<reasoning>\nlet me think {not json}\n</reasoning>\n{\"verdict\":\"approve\"}";
    let verdict = parse(Some(text), "opencode");
    assert_eq!(verdict, plain(Verdict::Approve, None, "opencode"));
}

#[test]
fn falls_back_to_advisory_flagging_for_non_json_verifier_output() {
    let verdict = parse(Some("I am not comfortable approving this."), "deepseek");
    assert_eq!(verdict.verdict, Verdict::FlagIssues);
    assert_eq!(verdict.verifier_provider, "deepseek");
}

const APPROVE: &str = r#"{"verdict":"approve"}"#;

#[test]
fn selects_a_different_canonical_provider_and_forwards_the_review_prompt() {
    run(async {
        let reviewer = Reviewer::new("kimi", true, says(APPROVE)).without_chat_stream();
        let verify = verifier(
            Manager {
                candidates: Some(vec![("Claude", "model-a"), ("Kimi (Moonshot)", "model-b")]),
                available: vec![("Kimi (Moonshot)", "model-b")],
                builds: Some(("kimi", reviewer.clone())),
                any_name: false,
            },
            None,
        );
        let verdict = verify(worker_node(), chat_context()).await.unwrap();
        assert_eq!(verdict, plain(Verdict::Approve, None, "kimi"));
        assert_eq!(reviewer.chats.get(), 1);
        assert_eq!(reviewer.streams.get(), 0);
    });
}

#[test]
fn reviews_with_the_workers_own_provider_when_no_other_is_healthy_and_says_so() {
    run(async {
        let own = Reviewer::new("opencode", false, says(APPROVE));
        let verify = verifier(
            Manager {
                candidates: Some(vec![("OpenCode (Zen/Go)", "model-a")]),
                available: vec![("OpenCode (Zen/Go)", "model-a")],
                builds: Some(("opencode", own.clone())),
                any_name: false,
            },
            None,
        );
        let mut node = worker_node();
        node.provider = "opencode".to_string();
        let verdict = verify(node, chat_context()).await.unwrap();
        assert_eq!(own.chats.get(), 1);
        assert_eq!(verdict.verdict, Verdict::Approve);
        assert_eq!(verdict.independent, Some(false));
        assert!(verdict.verifier_provider.contains("same provider"));
        assert!(
            !issues(&verdict)
                .iter()
                .any(|i| i.contains("verification_skipped"))
        );
    });
}

#[test]
fn still_skips_when_the_workers_own_provider_is_in_cooldown_too() {
    run(async {
        let registry = health();
        registry.record_overloaded("opencode", "quota wall");
        let verify = create_supervisor_node_verifier(
            std::rc::Rc::new(Manager {
                available: vec![("OpenCode (Zen/Go)", "model-a")],
                ..Manager::default()
            }),
            registry,
            None,
        );
        let mut node = worker_node();
        node.provider = "opencode".to_string();
        let verdict = verify(node, chat_context()).await.unwrap();
        // No reviewer ran at all: reported as not verified, never as a flag.
        assert_eq!(verdict.verdict, Verdict::Skipped);
        assert_eq!(verdict.unanswered, Some(Unanswered::NoHealthyVerifier));
        assert!(issues(&verdict)[0].contains("verification_skipped"));
    });
}

#[test]
fn a_reviewer_that_threw_reviewed_nothing_skipped_with_its_error_kept() {
    run(async {
        let reviewer = Reviewer::new(
            "kimi",
            false,
            Reply {
                chunks: Vec::new(),
                result: Err(AppError::new("socket hang up")),
            },
        );
        let verify = verifier(
            Manager {
                available: vec![("Kimi (Moonshot)", "model-b")],
                builds: Some(("kimi", reviewer.clone())),
                ..Manager::default()
            },
            None,
        );
        let verdict = verify(worker_node(), chat_context()).await.unwrap();
        assert_eq!(reviewer.chats.get(), 1);
        let mut expected = plain(Verdict::Skipped, Some("socket hang up"), "kimi");
        expected.unanswered = Some(Unanswered::Threw);
        assert_eq!(verdict, expected);
    });
}

fn deepseek(reviewer: &std::rc::Rc<Reviewer>) -> Manager {
    Manager {
        candidates: Some(vec![("Claude", "model-a"), ("DeepSeek", "model-c")]),
        available: vec![("DeepSeek", "model-c")],
        builds: Some(("deepseek", reviewer.clone())),
        any_name: false,
    }
}

#[test]
fn routes_the_verification_review_through_chat_stream_when_the_reviewer_streams() {
    run(async {
        let reply = Reply {
            chunks: vec![r#"{"verdict":"#, r#""approve"}"#],
            result: Ok(response(APPROVE, None)),
        };
        let reviewer = Reviewer::new("deepseek", true, reply);
        let verify = verifier(deepseek(&reviewer), None);
        let verdict = verify(worker_node(), chat_context()).await.unwrap();
        assert_eq!(verdict, plain(Verdict::Approve, None, "deepseek"));
        assert_eq!(reviewer.streams.get(), 1);
        assert_eq!(reviewer.chats.get(), 0);
    });
}

#[test]
fn recovers_a_slow_reviewer_that_streams_chunks_but_returns_empty_response_text() {
    run(async {
        let reply = Reply {
            chunks: vec![r#"{"verdict":"reject","#, r#""issues":["No tests"]}"#],
            result: Ok(response("", None)),
        };
        let reviewer = Reviewer::new("deepseek", true, reply);
        let verify = verifier(deepseek(&reviewer), None);
        let verdict = verify(worker_node(), chat_context()).await.unwrap();
        assert_eq!(verdict.verdict, Verdict::Reject);
        assert_eq!(verdict.verifier_provider, "deepseek");
        assert_eq!(reviewer.streams.get(), 1);
    });
}

#[test]
fn with_streaming_enabled_false_reviews_through_chat_never_chat_stream() {
    run(async {
        let reviewer = Reviewer::new("deepseek", true, says(APPROVE));
        let verify = verifier(
            Manager {
                available: vec![("DeepSeek", "model-c")],
                builds: Some(("deepseek", reviewer.clone())),
                ..Manager::default()
            },
            Some(false),
        );
        let verdict = verify(worker_node(), chat_context()).await.unwrap();
        assert_eq!(verdict.verdict, Verdict::Approve);
        assert_eq!(verdict.verifier_provider, "deepseek");
        assert_eq!(reviewer.chats.get(), 1);
        assert_eq!(reviewer.streams.get(), 0);
    });
}
