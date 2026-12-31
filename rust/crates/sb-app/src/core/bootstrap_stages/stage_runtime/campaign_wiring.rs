//! The collaborators the campaign manager is built with (`stage-runtime.ts`): the compile
//! gate, the PlayMode suite, the player run and the way back to the conversation.

use std::rc::Rc;

use sb_acceptance::campaign::producer_failure::ProducerFailure;
use sb_acceptance::campaign::scope_types::{AcceptanceSuiteRunner, SuiteAnswer};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_campaign::campaign::campaign_manager::CampaignMessenger;
use sb_campaign::campaign::campaign_manager::manager::{
    BuildPlayer, PlayerFailure, RunAnswer, RunPlayer, RunPlaymodeSuite, VerifyCompile,
};
use sb_campaign::campaign::campaign_manager::scope_service::CompileVerdict;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_contracts::AppError;
pub use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;
use sb_js::JsString;
use sb_js::json::Object;
use sb_log::sanitize_secrets;

use super::evidence::verdicts::build_evidence_from_tool_result;
use super::text::{digits, group, says};
use super::tools::{StageTools, project_context};
use crate::core::bootstrap_stages::producer_receipt_text::extract_receipt;

fn not_registered(tool: &str) -> AppError {
    AppError::new(format!("{tool} is not registered"))
}

/// The delivery gate's compile verdict, from the COMPILER rather than a report.
pub fn make_verify_compile(registry: Rc<dyn StageTools>) -> VerifyCompile {
    Rc::new(move |project_root, evidence_run_id| {
        let registry = registry.clone();
        Box::pin(async move {
            if !registry.offers("unity_verify_change") {
                return Ok(CompileVerdict {
                    ok: false,
                    ran: false,
                    detail: Some("unity_verify_change is not registered".into()),
                    receipt: None,
                    errors: None,
                    refused: None,
                });
            }
            let mut input = Object::new();
            if let Some(id) = &evidence_run_id {
                input.insert("evidenceRunId", id.as_str());
            }
            let result = registry
                .run(
                    "unity_verify_change",
                    input,
                    project_context(&project_root, true),
                )
                .await?;
            Ok(compile_verdict(
                &result.content,
                result.is_error == Some(true),
            ))
        })
    })
}

fn compile_verdict(detail: &JsString, is_error: bool) -> CompileVerdict {
    let receipt = extract_receipt(detail);
    let verdict = |ok: bool, ran: bool, errors: Option<f64>, detail: JsString| CompileVerdict {
        ok,
        ran,
        errors,
        detail: Some(detail),
        receipt: receipt.clone(),
        refused: None,
    };
    let shown = || detail.slice(0, Some(300));
    let or = |fallback: &str| {
        let shown = shown();
        if shown.is_empty() {
            JsString::from(fallback)
        } else {
            shown
        }
    };
    let errors = group(r#""compileErrors"\s*:\s*(\d+)"#, "i", detail)
        .or_else(|| group(r"(\d+)\s*error\(s\)", "i", detail))
        .map(|count| digits(&count));
    // The tool's own error flag, read AFTER the count.
    if is_error {
        return match errors {
            Some(n) if n > 0.0 => verdict(false, true, errors, shown()),
            _ => verdict(false, false, None, or("the compile tool reported an error")),
        };
    }
    // A "failed" with no counted error is the killed-compile shape.
    let failed = says(r#""status"\s*:\s*"failed""#, detail);
    if failed && errors.is_none_or(|n| n == 0.0) {
        return verdict(false, false, errors, shown());
    }
    if says(
        r#""verified"\s*:\s*false|"status"\s*:\s*"(?:unknown|compiling|in[_ -]?progress|pending)"|\bstill compiling\b"#,
        detail,
    ) {
        return verdict(false, false, None, shown());
    }
    let said = says(
        r#""(?:lastSucceeded|success|compiled)"\s*:\s*true|"exitCode"\s*:\s*0|"status"\s*:\s*"(?:ok|success|succeeded|passed)""#,
        detail,
    );
    if errors.is_none() && !said {
        return verdict(
            false,
            false,
            None,
            or("the compile tool answered nothing measurable"),
        );
    }
    verdict(
        !failed && errors.unwrap_or(0.0) == 0.0,
        true,
        errors,
        shown(),
    )
}

/// How much of the tool's output a suite run hands back.
pub const PLAYMODE_SUITE_CONTENT_CAP: i64 = 20_000;

/// The campaign's own run of the PlayMode suite; a filter narrows it to the named tests.
pub fn make_run_playmode_suite(registry: Rc<dyn StageTools>) -> AcceptanceSuiteRunner {
    Rc::new(move |project_root, evidence_run_id, filter| {
        let registry = registry.clone();
        Box::pin(async move {
            if !registry.offers("unity_playmode_verify") {
                return Err(not_registered("unity_playmode_verify"));
            }
            let mut input = Object::new();
            input.insert("evidenceRunId", evidence_run_id.as_str());
            for (key, value) in [
                ("testFilter", &filter.test_filter),
                ("categories", &filter.categories),
            ] {
                let value = value.as_deref().map(sb_js::trim).unwrap_or_default();
                if !value.is_empty() {
                    input.insert(key, value);
                }
            }
            let result = registry
                .run(
                    "unity_playmode_verify",
                    input,
                    project_context(&project_root, false),
                )
                .await?;
            let content = result.content;
            Ok(SuiteAnswer {
                receipt: extract_receipt(&content),
                detail: (result.is_error == Some(true)).then(|| content.slice(0, Some(300))),
                content: Some(content.slice(0, Some(PLAYMODE_SUITE_CONTENT_CAP))),
            })
        })
    })
}

/// The same run with no filter, as `runPlaymodeSuite` takes it.
pub fn whole_playmode_suite(run: AcceptanceSuiteRunner) -> RunPlaymodeSuite {
    Rc::new(move |project_root, evidence_run_id| {
        let answer = run(project_root, evidence_run_id, Default::default());
        Box::pin(async move {
            let answer = answer.await?;
            Ok(Some(RunAnswer {
                receipt: answer.receipt,
                detail: answer.detail,
            }))
        })
    })
}

/// Plays the built artifact through `unity_run_player`; the tool's own failure is thrown, with
/// its receipt.
pub fn make_run_player(registry: Rc<dyn StageTools>) -> RunPlayer {
    Rc::new(move |project_root, artifact_path, spec, dispatch| {
        let registry = registry.clone();
        Box::pin(async move {
            if !registry.offers("unity_run_player") {
                return Err(PlayerFailure::from(not_registered("unity_run_player")));
            }
            // The requirement sets the allowances.
            let mut input = Object::new();
            input.insert("artifactPath", artifact_path);
            let spec = spec.unwrap_or_default();
            if let Some(sessions) = &spec.sessions {
                input.insert("sessions", sessions.as_str());
            }
            for (key, value) in [
                ("maxActions", spec.max_actions),
                ("deadlineSeconds", spec.deadline_seconds),
                ("bootDeadlineSeconds", spec.boot_deadline_seconds),
            ] {
                if let Some(value) = value {
                    input.insert(key, value);
                }
            }
            if let Some(required) = spec.outcome_required {
                input.insert("outcomeRequired", required);
            }
            if let Some(dispatch) = &dispatch {
                input.insert("evidenceRunId", dispatch.run_id.as_str());
                if let Some(target) = &dispatch.target {
                    input.insert("evidenceTarget", target.as_str());
                }
            }
            let result = registry
                .run(
                    "unity_run_player",
                    input,
                    project_context(&project_root, false),
                )
                .await
                .map_err(PlayerFailure::from)?;
            // The whole refusal: the producer names the artifact first.
            let content = result.content;
            let receipt = extract_receipt(&content);
            if result.is_error == Some(true) {
                let message = if content.is_empty() {
                    JsString::from("unity_run_player failed")
                } else {
                    content
                };
                let failure =
                    ProducerFailure::new(message.slice(0, Some(2000)).to_string_lossy(), receipt);
                let mut error = AppError::new(failure.message);
                error.name = ProducerFailure::NAME.to_owned();
                return Err(PlayerFailure {
                    error,
                    receipt: failure.receipt,
                });
            }
            Ok(Some(RunAnswer {
                receipt,
                detail: None,
            }))
        })
    })
}

/// Markdown out, and an HONEST answer about whether it left: a channel that can tell a queued
/// message from a sent one is asked.
pub fn make_campaign_messenger(
    channel: Rc<dyn HubMember>,
    after_send: Rc<dyn Fn()>,
) -> CampaignMessenger {
    Rc::new(move |chat_id, markdown| {
        let channel = channel.clone();
        let after_send = after_send.clone();
        Box::pin(async move {
            let text = sanitize_secrets(markdown).map_err(|e| AppError::new(e.message))?;
            if let Some(sent) = channel.markdown_delivered(&chat_id, &text) {
                let delivered = sent.await?;
                after_send();
                if !delivered {
                    return Err(AppError::new(
                        "the message was queued for a client that is not connected — nobody has read it yet",
                    ));
                }
                return Ok(());
            }
            channel.send_markdown(&chat_id, &text, None).await?;
            after_send();
            Ok(())
        })
    })
}

/// The `buildPlayer` of the campaign: the delivery artifact, built from the project root through
/// the tool a sprint uses, and read from the tool's own verdict.
pub fn make_build_player(registry: Rc<dyn StageTools>) -> BuildPlayer {
    Rc::new(move |project_root, target, evidence_run_id| {
        let registry = registry.clone();
        Box::pin(async move {
            if !registry.offers("unity_build_player") {
                return Ok(PlayerBuildEvidence {
                    ran: false,
                    detail: Some("unity_build_player is not registered".into()),
                    ..PlayerBuildEvidence::default()
                });
            }
            // The design's platform, when it names one, and the run this dispatch answers for.
            let mut input = Object::new();
            if let Some(target) = target.as_deref().filter(|t| !t.is_empty()) {
                input.insert("target", target);
            }
            if let Some(run_id) = evidence_run_id.as_deref().filter(|r| !r.is_empty()) {
                input.insert("evidenceRunId", run_id);
            }
            let result = registry
                .run(
                    "unity_build_player",
                    input,
                    project_context(&project_root, false),
                )
                .await?;
            build_evidence_from_tool_result(&result)
        })
    })
}
