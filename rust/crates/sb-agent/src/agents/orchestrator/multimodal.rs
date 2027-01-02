//! The user message content of a turn, with image attachments as vision blocks.

use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::types::index::ImageSource;
use sb_js::{JsString, js_join};
use sb_net::utils::media_processor::{is_vision_compatible, to_base64_image_source};

/// The prompt when a user sends an image with no text.
pub const DEFAULT_IMAGE_PROMPT: &str = "What is in this image?";

/// `a.mimeType && isVisionCompatible(a.mimeType) && (a.data || a.url)`.
pub(crate) fn is_vision_image(a: &Attachment) -> bool {
    a.mime_type
        .as_deref()
        .is_some_and(|m| !m.is_empty() && is_vision_compatible(m))
        && (a.data.is_some() || a.url.as_deref().is_some_and(|u| !u.is_empty()))
}

fn notes<'a>(attachments: impl Iterator<Item = &'a Attachment>) -> JsString {
    let notes: Vec<JsString> = attachments
        .map(|a| {
            let mut note = JsString::from("[Attached: ");
            note.push(&a.name);
            note.push_str(&format!(
                " ({})]",
                a.mime_type.as_deref().unwrap_or("unknown")
            ));
            note
        })
        .collect();
    js_join(&notes, "\n")
}

/// `text ? `${text}\n\n${notes}` : notes`.
fn with_notes(text: &JsString, notes: &JsString) -> JsString {
    if text.is_empty() {
        return notes.clone();
    }
    let mut out = text.clone();
    out.push_str("\n\n");
    out.push(notes);
    out
}

pub fn build_user_content(
    text: &JsString,
    attachments: Option<&[Attachment]>,
    supports_vision: bool,
) -> UserContent {
    let Some(attachments) = attachments.filter(|a| !a.is_empty()) else {
        return UserContent::Text(text.clone());
    };
    let (images, others): (Vec<&Attachment>, Vec<&Attachment>) =
        attachments.iter().partition(|a| is_vision_image(a));

    // No vision support or no image: text notes.
    if !supports_vision || images.is_empty() {
        return UserContent::Text(with_notes(text, &notes(attachments.iter())));
    }

    let mut text_part = text.clone();
    if !others.is_empty() {
        text_part = with_notes(&text_part, &notes(others.into_iter()));
    }
    if text_part.is_empty() {
        text_part = JsString::from(DEFAULT_IMAGE_PROMPT);
    }
    let mut content = vec![MessageContent::Text { text: text_part }];
    for image in images {
        let mime = image.mime_type.as_deref().unwrap_or_default();
        if let Some(data) = &image.data {
            content.push(MessageContent::Image {
                source: to_base64_image_source(data, mime),
            });
        } else if let Some(url) = image.url.as_deref().filter(|u| !u.is_empty()) {
            content.push(MessageContent::Image {
                source: ImageSource::Url {
                    url: url.to_owned(),
                },
            });
        }
    }
    UserContent::Blocks(content)
}
