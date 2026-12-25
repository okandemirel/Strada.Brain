//! `channels/attachment-rejection.ts`: files that did not reach the brain usable, and the reply
//! that says so.

use sb_js::JsString;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedAttachment {
    pub name: JsString,
    pub reason: String,
}

pub const ATTACHMENT_DOWNLOAD_FAILED: &str = "it could not be downloaded";
pub const ATTACHMENT_CONTENT_MISMATCH: &str = "its content does not match its declared type";

pub fn rejected_attachments_reply(rejected: &[RejectedAttachment]) -> JsString {
    let mut reply = JsString::from(if rejected.len() == 1 {
        "Your file was"
    } else {
        "Your files were"
    });
    reply.push_str(" not accepted: ");
    for (i, file) in rejected.iter().enumerate() {
        if i > 0 {
            reply.push_str(", ");
        }
        reply.push_str("\"");
        reply.push(&file.name);
        reply.push_str("\" (");
        reply.push_str(&file.reason);
        reply.push_str(")");
    }
    reply.push_str(
        ". Nothing from this message was sent to the brain — please resend it in a supported \
         format (PDF, TXT or CSV for documents) or paste the text.",
    );
    reply
}
