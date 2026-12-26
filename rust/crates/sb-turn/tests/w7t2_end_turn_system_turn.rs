//! `orchestrator-end-turn-handler.system-turn.test.ts`.
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_js::JsString;
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, SessionManager, SessionManagerDeps, SessionRef,
};
use sb_turn::agents::orchestrator_clarification::ClarificationKind;
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::orchestrator_reflection_handler::types::LoopAction;
use sb_turn::agents::test_hooks::{self, Hooks};
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;
use sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecisionKind;
use w7t2_end_turn_support::*;

const SAID: &str = "add a dark-mode toggle to the settings screen";
const VISIBILITY_GATE: &str =
    "[VISIBILITY] That draft is an internal plan; carry it out before answering.";
const CLARIFICATION_GATE: &str = "[CLARIFICATION] Do not ask; the request names the screen.";

struct Silent;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Silent {
    async fn send_text(&self, _chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        _chat_id: &str,
        _markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl InteractionPolicy for Silent {
    fn get(&self, _chat_id: &str) -> Option<InteractionGateState> {
        None
    }
}

fn interactive_session() -> (Rc<SessionManager>, SessionRef) {
    let manager = SessionManager::new(SessionManagerDeps {
        channel: Rc::new(Silent),
        interaction_policy: Rc::new(Silent),
        active_goal_trees: Rc::default(),
        pending_resume_trees: Rc::default(),
        memory_manager: None,
        session_summarizer: None,
        re_retrieval_config: None,
        embedding_provider: None,
        rag_pipeline: None,
        instinct_retriever: None,
        event_emitter: None,
        task_execution_store: None,
        sessions_dir: None,
    })
    .unwrap();
    let session = manager.get_or_create_session("chat-1").unwrap();
    manager.append_visible_user_message(&session, SAID);
    (manager, session)
}

async fn turn(session: &SessionRef) -> LoopAction {
    let mut f = fixture(
        SAID,
        Some("## Plan\n1. Open the settings screen"),
        task(UNLISTED),
    );
    f.core.chat_id = "chat-1".to_owned();
    f.core.identity_key = "id-1".to_owned();
    f.core.session = Rc::clone(session);
    let ctx = InteractiveEndTurnContext {
        core: f.core,
        interactive: f.interactive,
        default_language: "en".to_owned(),
        profile_language: None,
    };
    sb_rt::start(handle_interactive_end_turn(
        create_initial_state(js(SAID)),
        ctx,
    ))
    .await
    .unwrap()
}

fn assert_gate_is_not_what_the_user_said(
    manager: &SessionManager,
    session: &SessionRef,
    result: &LoopAction,
    gate: &str,
) {
    assert!(matches!(result, LoopAction::Continue { .. }));
    let last = messages(session).pop().unwrap();
    assert_eq!(last.get("role").and_then(|v| v.as_str()), Some(&js("user")));
    assert_eq!(content(&last), gate);
    let said = manager.extract_last_user_message(session).unwrap();
    assert_eq!(said.to_string_lossy(), SAID);
}

#[test]
fn the_visibility_boundarys_internal_continue_4a() {
    world(async {
        let (manager, session) = interactive_session();
        let mut hooks = Hooks::default();
        draft_clarification_once(&mut hooks, clarification(ClarificationKind::None, None));
        verifier_once(&mut hooks, approve());
        visible_draft_once(
            &mut hooks,
            boundary(
                InteractionBoundaryDecisionKind::InternalContinue,
                None,
                "internal plan artifact",
                Some(VISIBILITY_GATE),
            ),
        );
        test_hooks::set(hooks);

        let result = turn(&session).await;

        assert_gate_is_not_what_the_user_said(&manager, &session, &result, VISIBILITY_GATE);
    });
}

#[test]
fn a_clarification_gate_push_continuation_messages() {
    world(async {
        let (manager, session) = interactive_session();
        let mut hooks = Hooks::default();
        draft_clarification_once(
            &mut hooks,
            clarification(ClarificationKind::Continue, Some(CLARIFICATION_GATE)),
        );
        test_hooks::set(hooks);

        let result = turn(&session).await;

        assert_gate_is_not_what_the_user_said(&manager, &session, &result, CLARIFICATION_GATE);
    });
}
