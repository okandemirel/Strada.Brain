//! `delegation-authorization.test.ts` and `provider-refusal.test.ts`.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_replay::TempDir;
use sb_security::security::user_authorized_paths::AuthorizedStore;

/// An orchestrator over a shared authorization store, or its own.
fn over(store: Option<&Rc<RefCell<AuthorizedStore>>>, project: &TempDir) -> Rc<Orchestrator> {
    let model = Model::new(queued(Vec::new(), None));
    let channel: Rc<Chan> = Rc::default();
    let mut opts: OrchestratorOptions = options(&model, Vec::new(), &channel, &project.path());
    opts.authorized_paths_store = store.cloned();
    Orchestrator::new(opts).unwrap()
}

fn with_one(test: impl FnOnce(Rc<Orchestrator>) + 'static) {
    let test = Rc::new(RefCell::new(Some(test)));
    run(async move {
        let project = TempDir::new().unwrap();
        let orch = over(None, &project);
        if let Some(test) = test.borrow_mut().take() {
            test(orch.clone());
        }
        orch.dispose().await;
    });
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

mod delegation_authorization {
    use super::*;

    const NAMED: &str = "/home/tester/inbox/orchard-survey.docx";

    #[test]
    fn hands_the_parents_paths_to_the_delegates_own_chat_id() {
        with_one(|child| {
            child.seed_user_authorized_paths("delegation-sub-1", &paths(&[NAMED]));
            assert_eq!(
                child.user_authorized_paths_snapshot("delegation-sub-1"),
                paths(&[NAMED])
            );
        });
    }

    #[test]
    fn authorizes_nothing_for_a_chat_that_was_given_nothing() {
        with_one(|child| {
            child.seed_user_authorized_paths("delegation-sub-1", &paths(&["/a/b.docx"]));
            assert!(
                child
                    .user_authorized_paths_snapshot("delegation-sub-2")
                    .is_empty()
            );
        });
    }

    #[test]
    fn widens_rather_than_replaces() {
        with_one(|child| {
            child.seed_user_authorized_paths("c", &paths(&["/a.docx"]));
            child.seed_user_authorized_paths("c", &paths(&["/b.docx"]));
            assert_eq!(
                child.user_authorized_paths_snapshot("c"),
                paths(&["/a.docx", "/b.docx"])
            );
        });
    }

    #[test]
    fn does_nothing_when_the_parent_held_no_authorization() {
        with_one(|child| {
            child.seed_user_authorized_paths("c", &[]);
            assert!(child.user_authorized_paths_snapshot("c").is_empty());
        });
    }

    #[test]
    fn does_not_duplicate_a_path_handed_down_twice() {
        with_one(|child| {
            child.seed_user_authorized_paths("c", &paths(&["/a.docx"]));
            child.seed_user_authorized_paths("c", &paths(&["/a.docx"]));
            assert_eq!(
                child.user_authorized_paths_snapshot("c"),
                paths(&["/a.docx"])
            );
        });
    }

    #[test]
    fn lets_a_sub_agent_see_what_the_root_was_told() {
        run(async {
            let project = TempDir::new().unwrap();
            let shared = Rc::new(RefCell::new(AuthorizedStore::default()));
            let root = over(Some(&shared), &project);
            let sub = over(Some(&shared), &project);
            root.seed_user_authorized_paths("cli-local", &paths(&[NAMED]));
            assert_eq!(
                sub.user_authorized_paths_snapshot("cli-local"),
                paths(&[NAMED])
            );
            root.dispose().await;
            sub.dispose().await;
        });
    }

    #[test]
    fn keeps_chats_apart_even_when_the_store_is_shared() {
        run(async {
            let project = TempDir::new().unwrap();
            let shared = Rc::new(RefCell::new(AuthorizedStore::default()));
            let root = over(Some(&shared), &project);
            let sub = over(Some(&shared), &project);
            root.seed_user_authorized_paths("chat-a", &paths(&["/a.docx"]));
            assert!(sub.user_authorized_paths_snapshot("chat-b").is_empty());
            root.dispose().await;
            sub.dispose().await;
        });
    }

    #[test]
    fn an_orchestrator_given_no_store_keeps_its_own() {
        run(async {
            let project = TempDir::new().unwrap();
            let shared = Rc::new(RefCell::new(AuthorizedStore::default()));
            let root = over(Some(&shared), &project);
            let isolated = over(None, &project);
            root.seed_user_authorized_paths("cli-local", &paths(&["/a.docx"]));
            assert!(
                isolated
                    .user_authorized_paths_snapshot("cli-local")
                    .is_empty()
            );
            root.dispose().await;
            isolated.dispose().await;
        });
    }
}

mod provider_refusal {
    use super::*;

    const TURN_CALL: &str = include_str!("../src/agents/orchestrator/turn_call.rs");
    const COMPACTION: &str = include_str!("../src/agents/orchestrator/compaction.rs");

    fn refuses(message: &str) -> bool {
        Orchestrator::is_provider_refusal_for_tests(message).unwrap()
    }

    #[test]
    fn treats_a_quota_403_that_arrived_before_the_run_began_as_a_refusal() {
        assert!(refuses(
            "Kimi (Moonshot) API error 403: {\"error\":{\"message\":\"You've reached your usage \
             limit for this billing cycle. Your quota will be refreshed in the next cycle.\"}}"
        ));
    }

    #[test]
    fn treats_an_auth_failure_and_a_rate_limit_the_same_way() {
        assert!(refuses("API error 401: invalid api key"));
        assert!(refuses("API error 429: too many requests"));
    }

    #[test]
    fn does_not_treat_a_dropped_stream_as_a_refusal() {
        assert!(!refuses("terminated"));
        assert!(!refuses("socket hang up"));
        assert!(!refuses("fetch failed"));
        assert!(!refuses("Provider sent no response within 30000ms"));
    }

    #[test]
    fn does_not_mistake_our_own_vocabulary_for_the_providers_refusal() {
        assert!(!refuses("context limit reached, compacting the transcript"));
        assert!(!refuses("token usage 41200 of 120000 for this cycle"));
        assert!(!refuses("step limit exceeded, replanning"));
    }

    /// The text of the streaming error path, from its log line to the fallback.
    fn streaming_error_path() -> &'static str {
        let (_, after) = TURN_CALL.split_once("\"Silent stream error\"").unwrap();
        after.split_once("silent_stream_fallback(").unwrap().0
    }

    #[test]
    fn actually_consults_this_from_the_streaming_path() {
        let decision = streaming_error_path();
        assert!(decision.contains("Self::is_provider_refusal(&error.message)"));
        assert!(decision.contains("record_provider_health_failure"));
    }

    #[test]
    fn says_nothing_about_a_missing_error() {
        // `String(error ?? "")`: a missing error is the empty message.
        assert!(!refuses(""));
    }

    #[test]
    fn the_streaming_error_branch_compacts_the_session_before_the_fallback() {
        // One branch here: the v1 watchdog arm is not ported.
        assert_eq!(TURN_CALL.matches("\"Silent stream error\"").count(), 1);
        let window = streaming_error_path();
        assert!(window.contains(
            "self.compact_session_after_hard_timeout(\n            &error.message,\n            \
             &call.session,\n            &call.chat_id,\n            \
             Some(&call.provider.name()),\n            request_overhead_chars,\n        )?;"
        ));
        assert!(TURN_CALL.contains(
            "let request_overhead_chars = (effective_prompt.len()\n            \
             + call.turn_context.as_ref().map_or(0, JsString::len)\n            \
             + tool_definition_chars(Some(&tools_as_values)))"
        ));
    }

    #[test]
    fn the_hung_turns_size_becomes_the_providers_learned_context_ceiling() {
        let (before, body) = COMPACTION
            .split_once("fn compact_session_after_hard_timeout(")
            .unwrap();
        let (body, _) = body.split_once("compact_for_retry(").unwrap();
        assert!(body.contains(
            "record_context_ceiling(\n                plan.as_ref()\n                    \
             .map_or(provider_name, |p| p.provider_name.as_str()),\n                observed,"
        ));
        let (plan, _) = before.split_once("decide_compaction(").unwrap();
        assert!(plan.contains(
            "effective_context_window(\n            provider_name,\n            \
             declared.unwrap_or(DEFAULT_CONTEXT_WINDOW),\n            CeilingScope {\n                \
             model: model_id,"
        ));
    }
}
