//! Asking a provider that can actually see.

use std::fs;
use std::io::Read;
use std::rc::Rc;

use base64::Engine;
use sb_budget::agents::providers::billed_call::{ProviderCallBilling, billed_chat};
use sb_budget::campaign::campaign_billing::{campaign_billing, visual_conformance_billing};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::types::index::ImageSource;
use sb_js::number::to_fixed;
use sb_js::trim_units;
use sb_js::{JsError, JsString};
use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_log::node_fs;

use super::acceptance::VisualNotMeasuredReason;
use super::frame_select::FrameSelection;
use super::look_description::LookDescription;
use crate::campaign::model::text_enum;

text_enum!(
    /// Never a silent pass.
    VisualCheckStatus { Checked => "checked", NotChecked => "not-checked" }
);

#[derive(Clone, Debug, PartialEq)]
pub struct VisualConformance {
    pub status: VisualCheckStatus,
    /// The model's one-line answer, or why nothing was asked.
    pub detail: JsString,
    /// The model's yes/no on "does the frame show the described game".
    pub matches: Option<bool>,
    pub frame_path: Option<String>,
    pub provider: Option<String>,
    /// Why nothing was checked, as a token.
    pub reason: Option<VisualNotMeasuredReason>,
}

/// The media type a frame is: its magic bytes when they are at hand, else its extension.
pub fn frame_media_type(path: &str, bytes: Option<&[u8]>) -> Result<&'static str, JsError> {
    if let Some(bytes) = bytes {
        if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Ok("image/jpeg");
        }
        if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
            return Ok("image/png");
        }
    }
    Ok(if re!(r"\.jpe?g$", "i").test(path)? {
        "image/jpeg"
    } else {
        "image/png"
    })
}

/// The largest frame sent to a vision provider.
pub const MAX_VISION_FRAME_BYTES: u64 = 5 * 1024 * 1024;

const VISION_SYSTEM: &str = "You are shown one frame captured from a running game, and the game design document's own \
description of how that game should look. Answer in ONE sentence: does the frame plausibly \
show the described game, and what is the most visible difference? Judge the SUBJECT, not the \
polish — an unfinished but correct scene is a match. Do not speculate about anything outside \
the frame. Then, on a second line, write exactly `MATCH: yes` or `MATCH: no`.";

/// The verdict line, when the model wrote one.
pub fn parse_match_line(text: impl Into<JsString>) -> Result<Option<bool>, JsError> {
    let text: JsString = text.into();
    let found = re!(r"\bMATCH:\s*(yes|no)\b", "i").exec_u(text.units())?;
    Ok(found
        .and_then(|m| m.captures.get(1).copied().flatten())
        // "yes" is three units and "no" two.
        .map(|(from, to)| to - from == 3))
}

fn not_checked(
    reason: VisualNotMeasuredReason,
    detail: impl Into<JsString>,
    frame_path: Option<&str>,
    provider: Option<&str>,
) -> VisualConformance {
    VisualConformance {
        status: VisualCheckStatus::NotChecked,
        detail: detail.into(),
        matches: None,
        frame_path: frame_path.map(str::to_owned),
        provider: provider.map(str::to_owned),
        reason: Some(reason),
    }
}

/// `prefix` + `text` + `suffix`, keeping the text's own units.
fn around(prefix: &str, text: &JsString, suffix: &str) -> JsString {
    let mut out = JsString::from(prefix);
    out.push(text);
    out.push_str(suffix);
    out
}

enum FrameRead {
    TooLarge(u64),
    Bytes(Vec<u8>),
}

/// `statSync` then `readFileSync`, failing with Node's message.
fn read_frame(path: &str) -> Result<FrameRead, String> {
    if path.contains('\0') {
        return Err(node_fs::null_byte_path("path", path));
    }
    let meta = fs::metadata(path).map_err(|e| format!("{}, stat '{path}'", node_fs::reason(&e)))?;
    if meta.len() > MAX_VISION_FRAME_BYTES {
        return Ok(FrameRead::TooLarge(meta.len()));
    }
    let mut file = fs::File::open(path).map_err(|e| {
        crate::campaign::how_to_run::folder_read_refusal(path)
            .unwrap_or_else(|| format!("{}, open '{path}'", node_fs::reason(&e)))
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("{}, read", node_fs::reason(&e)))?;
    Ok(FrameRead::Bytes(bytes))
}

/// `vision_provider` must claim vision on its own capabilities; never pass a fallback chain.
pub async fn judge_visual_conformance(
    look: LookDescription,
    frame: FrameSelection,
    vision_provider: Option<(Rc<dyn IAIProvider>, String)>,
) -> Result<VisualConformance, JsError> {
    if !look.found {
        let why = look.reason.as_deref().unwrap_or("no look description");
        return Ok(not_checked(
            VisualNotMeasuredReason::NoLookDescription,
            format!("visual conformance not checked — {why}"),
            None,
            None,
        ));
    }
    let Some(path) = frame.path.as_deref().filter(|p| !p.is_empty()) else {
        let why = frame.reason.as_deref().unwrap_or("no frame");
        return Ok(not_checked(
            VisualNotMeasuredReason::NoFrame,
            format!("visual conformance not checked — {why}"),
            None,
            None,
        ));
    };
    let Some((provider, name)) = vision_provider else {
        return Ok(not_checked(
            VisualNotMeasuredReason::NoVisionProvider,
            "visual conformance not checked — no configured provider reports vision support",
            None,
            None,
        ));
    };

    let (image_base64, media_type) = match read_frame(path) {
        Ok(FrameRead::TooLarge(size)) => {
            let megabytes = to_fixed(size as f64 / 1024.0 / 1024.0, 1)?;
            return Ok(not_checked(
                VisualNotMeasuredReason::FrameTooLarge,
                format!(
                    "visual conformance not checked — the frame is {megabytes} MB, over the \
                     {} MB a vision provider accepts (capture at a smaller resolution)",
                    MAX_VISION_FRAME_BYTES / 1024 / 1024
                ),
                Some(path),
                None,
            ));
        }
        Ok(FrameRead::Bytes(bytes)) => (
            base64::engine::general_purpose::STANDARD.encode(&bytes),
            frame_media_type(path, Some(&bytes))?,
        ),
        Err(message) => {
            return Ok(not_checked(
                VisualNotMeasuredReason::FrameUnreadable,
                format!("visual conformance not checked — the frame could not be read ({message})"),
                Some(path),
                None,
            ));
        }
    };

    let billing = ProviderCallBilling::Ownerless(campaign_billing(visual_conformance_billing()));
    let empty = JsString::new();
    let ask = around(
        "The GDD says the game should look like this:\n\n",
        look.text.as_ref().unwrap_or(&empty),
        "",
    );
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Blocks(vec![
            MessageContent::Text { text: ask },
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: media_type.to_owned(),
                    data: image_base64,
                },
            },
        ]),
    })];
    let reply = billed_chat(
        provider,
        billing,
        JsString::from(VISION_SYSTEM),
        messages,
        Vec::new(),
        None,
    )
    .await;
    let failure = match reply {
        Ok(response) => {
            let full_text = trim_units(response.text.units());
            match answered(full_text) {
                Ok((answer, matches)) => {
                    if answer.is_empty() {
                        return Ok(not_checked(
                            VisualNotMeasuredReason::NoAnswer,
                            "visual conformance not checked — the vision provider returned no answer",
                            Some(path),
                            Some(&name),
                        ));
                    }
                    return Ok(VisualConformance {
                        status: VisualCheckStatus::Checked,
                        detail: JsString::from_units(answer),
                        matches,
                        frame_path: Some(path.to_owned()),
                        provider: Some(name),
                        reason: None,
                    });
                }
                Err(err) => err.to_string(),
            }
        }
        Err(err) => err.message,
    };
    let mut meta = Meta::new();
    meta.insert("provider", name.as_str());
    meta.insert("error", failure.as_str());
    let _ = get_logger_safe().warn("Visual conformance check failed", Some(meta));
    Ok(not_checked(
        VisualNotMeasuredReason::ProviderFailed,
        format!("visual conformance not checked — the vision provider failed ({failure})"),
        Some(path),
        Some(&name),
    ))
}

/// The first line that is not the verdict, cut at 300 units, and the verdict.
fn answered(full_text: &[u16]) -> Result<(Vec<u16>, Option<bool>), JsError> {
    let mut answer: Vec<u16> = Vec::new();
    for line in full_text.split(|&u| u == u16::from(b'\n')) {
        if !trim_units(line).is_empty() && !re!(r"^\s*MATCH:", "i").test_u(line)? {
            answer = trim_units(line).to_vec();
            answer.truncate(300);
            break;
        }
    }
    let matches = parse_match_line(JsString::from_units(full_text.to_vec()))?;
    Ok((answer, matches))
}
