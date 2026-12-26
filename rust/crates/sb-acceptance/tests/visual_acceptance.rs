//! `campaign/visual-acceptance.test.ts`. The three cases of "the delivery report the user reads"
//! drive `CampaignManager`, which is not here; they are left in `ported-tests.txt`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "w6e/inputs.rs"]
mod inputs;

use std::rc::Rc;

use async_trait::async_trait;
use sb_acceptance::campaign::campaign_status::{BuildCampaignStatusOptions, build_campaign_status};
use sb_acceptance::campaign::visual_conformance::*;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json;
use sb_replay::TempDir;

const FRAME_PATH: &str = "/proj/Recordings/f.png";

fn frame() -> FrameSelection {
    FrameSelection {
        path: Some(FRAME_PATH.to_owned()),
        captured_at_ms: Some(10.0),
        ..FrameSelection::default()
    }
}

fn checked(matches: Option<bool>, detail: &str) -> VisualConformance {
    VisualConformance {
        status: VisualCheckStatus::Checked,
        detail: detail.into(),
        matches,
        frame_path: Some(FRAME_PATH.to_owned()),
        provider: Some("anthropic".to_owned()),
        reason: None,
    }
}

const SKY: &str = "the frame shows an empty sky";

fn accept(result: &VisualConformance) -> VisualAcceptance {
    visual_acceptance(result, &frame(), AcceptanceOptions::default())
}

fn standing() -> AcceptanceOptions {
    AcceptanceOptions {
        unresolved: true,
        bounces: None,
    }
}

fn described(a: &VisualAcceptance) -> String {
    describe_visual_acceptance(Some(a)).to_string_lossy()
}

fn rendered(a: &VisualAcceptance) -> String {
    render_visual_acceptance(Some(a)).to_string_lossy()
}

fn caveat(a: Option<&VisualAcceptance>) -> Option<String> {
    visual_acceptance_caveat(a).map(|c| c.to_string_lossy())
}

struct Scripted(&'static str);

#[async_trait(?Send)]
impl IAIProvider for Scripted {
    fn name(&self) -> String {
        "test".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Ok(ProviderResponse {
            text: self.0.into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn judge(
    look_text: &str,
    frame: FrameSelection,
    provider: Option<Rc<dyn IAIProvider>>,
) -> VisualConformance {
    let look = LookDescription {
        found: true,
        text: Some(look_text.into()),
        ..LookDescription::default()
    };
    let provider = provider.map(|p| (p, "test".to_owned()));
    sb_rt::run(judge_visual_conformance(look, frame, provider))
        .unwrap()
        .unwrap()
}

#[test]
fn a_look_the_model_accepted_is_accepted_with_its_frame_and_provider() {
    let a = accept(&checked(
        Some(true),
        "low-poly cliffs in grey-blue, as described",
    ));
    assert_eq!(a.status.as_str(), "accepted");
    assert_eq!(a.frame_path.as_deref(), Some(FRAME_PATH));
    assert_eq!(a.provider.as_deref(), Some("anthropic"));
    assert_eq!(a.unresolved, None);
}

#[test]
fn a_mismatch_is_refused_never_downgraded_to_not_measured() {
    let a = visual_acceptance(
        &checked(Some(false), SKY),
        &frame(),
        AcceptanceOptions {
            unresolved: false,
            bounces: Some(1.0),
        },
    );
    assert_eq!(a.status.as_str(), "refused");
    assert_eq!(a.reason, None);
    assert!(a.detail.to_string_lossy().contains("empty sky"));
    assert!(described(&a).contains("REFUSED"));
    assert!(!described(&a).contains("NOT MEASURED"));
}

#[test]
fn a_refusal_that_outlived_its_bounce_is_unresolved_and_stands() {
    let a = visual_acceptance(
        &checked(Some(false), SKY),
        &frame(),
        AcceptanceOptions {
            unresolved: true,
            bounces: Some(1.0),
        },
    );
    assert_eq!(a.status.as_str(), "refused");
    assert_eq!(a.unresolved, Some(true));
    assert_eq!(a.bounces, Some(1.0));
    let block = rendered(&a);
    assert!(block.contains("NO MATCH"));
    assert!(block.contains("refusal STANDS"));
    assert!(!block.contains('✅'));
}

#[test]
fn no_vision_provider_is_not_measured_with_a_reason() {
    let result = judge("Hand-painted watercolour.", frame(), None);
    assert_eq!(result.reason.unwrap().as_str(), "no-vision-provider");
    let a = accept(&result);
    assert_eq!(a.status.as_str(), "not-measured");
    assert_eq!(a.reason.unwrap().as_str(), "no-vision-provider");
    let block = rendered(&a);
    assert!(block.contains("NOT MEASURED"));
    assert!(!block.contains('✅'));
}

#[test]
fn an_answer_with_no_match_line_is_not_a_verdict() {
    let a = accept(&checked(None, "it is hard to say from this angle"));
    assert_eq!(a.status.as_str(), "not-measured");
    assert_eq!(a.reason.unwrap().as_str(), "no-verdict-line");
    assert!(
        a.detail
            .to_string_lossy()
            .contains("it is hard to say from this angle")
    );
}

#[test]
fn the_truncated_frame_walk_is_disclosed_on_the_verdict() {
    let a = visual_acceptance(
        &checked(Some(true), SKY),
        &FrameSelection {
            truncated: Some(true),
            ..frame()
        },
        AcceptanceOptions::default(),
    );
    assert_eq!(a.frame_scan_truncated, Some(true));
    assert!(rendered(&a).contains("may not be the newest"));
}

#[test]
fn a_mismatch_the_provider_reported_survives_the_whole_path() {
    // The original reads `package.json` of its own folder; any file will do.
    let dir = TempDir::new().unwrap();
    let path = dir.join("frame.png");
    std::fs::write(&path, "{}").unwrap();
    let result = judge(
        "A painted village.",
        FrameSelection {
            path: Some(path),
            captured_at_ms: Some(1.0),
            ..FrameSelection::default()
        },
        Some(Rc::new(Scripted(
            "The frame shows grey boxes, not the painted village.\nMATCH: no",
        ))),
    );
    assert_eq!(result.status, VisualCheckStatus::Checked);
    let a = accept(&result);
    assert_eq!(a.status.as_str(), "refused");
    assert!(a.detail.to_string_lossy().contains("grey boxes"));
}

#[test]
fn an_accepted_look_adds_nothing_and_every_other_state_names_itself() {
    assert_eq!(caveat(Some(&accept(&checked(Some(true), SKY)))), None);
    assert!(caveat(None).unwrap().contains("NEVER judged"));
    let not_run = visual_acceptance_not_run(
        "no frame was captured",
        Some(VisualNotMeasuredReason::NoFrame),
    );
    assert!(caveat(Some(&not_run)).unwrap().contains("NOT measured"));
    let refused = visual_acceptance(&checked(Some(false), SKY), &frame(), standing());
    assert!(caveat(Some(&refused)).unwrap().contains("REFUSED"));
}

#[test]
fn a_refusal_the_sprint_was_sent_back_to_fix_is_not_a_delivery_caveat_yet() {
    assert_eq!(caveat(Some(&accept(&checked(Some(false), SKY)))), None);
}

#[test]
fn says_not_measured_when_no_milestone_ever_judged_the_look() {
    let block =
        delivery_visual_block(&[LookRecord::default(), LookRecord::default()]).to_string_lossy();
    assert!(block.contains("Does it look like the GDD?"));
    assert!(block.contains("VISUAL ACCEPTANCE NOT MEASURED"));
    assert!(!block.contains('✅'));
}

#[test]
fn renders_the_newest_verdict_not_the_first_one() {
    let old = visual_acceptance(&checked(Some(false), "old mismatch"), &frame(), standing());
    let new = accept(&checked(Some(true), "the painted village, as described"));
    let record = |v| LookRecord {
        visual_verdict: Some(v),
        visual_conformance: None,
    };
    let block = delivery_visual_block(&[record(&old), record(&new)]).to_string_lossy();
    assert!(block.contains("painted village"));
    assert!(!block.contains("old mismatch"));
}

#[test]
fn a_row_older_than_the_verdict_keeps_its_disclosure_and_says_so() {
    let legacy = JsString::from("**Does it look like the GDD?**\n- something old");
    let block = delivery_visual_block(&[LookRecord {
        visual_verdict: None,
        visual_conformance: Some(&legacy),
    }])
    .to_string_lossy();
    assert!(block.contains("something old"));
    assert!(block.contains("predates the visual-acceptance verdict"));
}

#[test]
fn carries_the_visual_verdict_for_every_milestone_not_measured_included() {
    let campaign = || {
        inputs::campaign(
            &json::parse(
                r#"{"id":"c1","chatId":"chat","channelType":"telegram","userId":"u","projectRoot":"/proj","state":"executing","draftAttempts":0,"currentMilestone":0,"createdAt":1,"updatedAt":2,"milestones":[{"id":"m1","title":"Ship","prompt":"p","status":"green","attempts":1}]}"#,
            )
            .unwrap(),
        )
    };
    let said = |c| {
        build_campaign_status(
            &c,
            &BuildCampaignStatusOptions {
                max_milestone_attempts: 3.0,
                milestone_time_box_ms: 1000.0,
                get_task: &|_| None,
                list_tasks: &|_| Vec::new(),
                scope_gate: None,
            },
        )
        .milestones[0]
            .visual_acceptance
            .to_string_lossy()
    };
    assert!(said(campaign()).contains("NOT MEASURED"));
    let mut refused = campaign();
    refused.campaign.milestones[0].evidence.visual_verdict = Some(visual_acceptance(
        &checked(Some(false), SKY),
        &frame(),
        standing(),
    ));
    let text = said(refused);
    assert!(text.contains("REFUSED"));
    assert!(text.contains("refusal standing"));
}
