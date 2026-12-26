//! The two end-turn handlers: the reflection handler's completion sequence with the end-turn
//! choices.

use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::agent_state::AgentState;
use sb_log::{Meta, get_logger};

use crate::agents::orchestrator_end_turn_handler::end_turn::mode::CompletionMode;
use crate::agents::orchestrator_intervention_pipeline::InterventionError;
use crate::agents::orchestrator_reflection_handler::decisions::complete_interactive;
use crate::agents::orchestrator_reflection_handler::finish::{
    Completion, complete_bg_done, complete_bg_question,
};
use crate::agents::orchestrator_reflection_handler::gates::{Evaluation, evaluate_bg_completion};
use crate::agents::orchestrator_reflection_handler::recovery::{
    apply_bg_reflection_loop_recovery, apply_bg_verifier_replan,
};
use crate::agents::orchestrator_reflection_handler::types::{
    BgHandlerContext, HandlerCore, InteractiveHandlerContext, LoopAction,
};

pub type EndTurnLoopAction = LoopAction;

#[derive(Clone)]
pub struct BgEndTurnContext {
    pub core: HandlerCore,
    pub bg: BgHandlerContext,
    pub task_classification: Option<TaskClassification>,
    pub daemon_mode: Option<bool>,
}

#[derive(Clone)]
pub struct InteractiveEndTurnContext {
    pub core: HandlerCore,
    pub interactive: InteractiveHandlerContext,
    pub default_language: String,
    pub profile_language: Option<String>,
}

pub async fn handle_bg_end_turn(
    agent_state: AgentState,
    ctx: BgEndTurnContext,
) -> Result<EndTurnLoopAction, InterventionError> {
    let BgEndTurnContext {
        core,
        bg,
        task_classification,
        daemon_mode,
    } = ctx;
    let mode = CompletionMode::EndTurn {
        daemon_mode: daemon_mode.unwrap_or(false),
    };
    let evaluation = evaluate_bg_completion(
        agent_state.clone(),
        core.clone(),
        bg.clone(),
        mode,
        task_classification,
    )
    .await?;
    match evaluation {
        Evaluation::Blocked { visible_text } => {
            complete_bg_question(agent_state, core, bg, visible_text).await
        }
        Evaluation::Done {
            visible_text,
            status,
            approved,
            boundary_reason,
        } => {
            let completion = Completion {
                visible_text,
                status,
                approved,
                boundary_reason,
            };
            complete_bg_done(agent_state, core, bg, mode, completion).await
        }
        Evaluation::VerifierReplan { gate, summary } => {
            apply_bg_verifier_replan(agent_state, core, bg, mode, summary, gate).await
        }
        Evaluation::LoopRecovery { directive } => {
            // Loop recovery leaves the state as it was where it asks for nothing else.
            let unchanged = Some(agent_state.clone());
            apply_bg_reflection_loop_recovery(agent_state, core, bg, mode, directive, unchanged)
                .await
        }
    }
}

/// `EMPTY_RESPONSE_FALLBACKS`.
fn empty_response_fallback(language: &str) -> &'static str {
    match language {
        "tr" => "Bir yanıt oluşturamadım. Sorunuzu yeniden ifade edebilir misiniz?",
        "ja" => "応答を生成できませんでした。質問を言い換えていただけますか？",
        "ko" => "응답을 생성할 수 없었습니다. 질문을 다시 표현해 주시겠어요?",
        "zh" => "我无法生成回复。您能重新表述您的问题吗？",
        "de" => "Ich konnte keine Antwort generieren. Könnten Sie Ihre Frage umformulieren?",
        "es" => "No pude generar una respuesta. ¿Podría reformular su pregunta?",
        "fr" => "Je n'ai pas pu générer de réponse. Pourriez-vous reformuler votre question ?",
        _ => "I wasn't able to generate a response. Could you rephrase your question?",
    }
}

pub async fn handle_interactive_end_turn(
    agent_state: AgentState,
    ctx: InteractiveEndTurnContext,
) -> Result<EndTurnLoopAction, InterventionError> {
    let logger = get_logger()?;
    let mode = CompletionMode::EndTurn { daemon_mode: false };
    let InteractiveEndTurnContext {
        core,
        interactive,
        default_language,
        profile_language,
    } = ctx;
    let empty_response = |new_state: AgentState| -> Result<LoopAction, InterventionError> {
        let language = profile_language.as_deref().unwrap_or(&default_language);
        let mut meta = Meta::new();
        meta.insert("chatId", core.chat_id.as_str());
        meta.insert("provider", core.current_assignment.provider_name.as_str());
        logger.warn("LLM returned empty response", Some(meta))?;
        Ok(LoopAction::Done {
            visible_text: empty_response_fallback(language).into(),
            new_state,
            status: None,
            awaits_answer: None,
        })
    };
    complete_interactive(
        &agent_state,
        &core,
        &interactive,
        mode,
        Some(&empty_response),
    )
    .await
}
