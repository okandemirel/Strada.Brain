//! The files handed to a chat: registration, the signed link, who may read it and the download.

use icu_normalizer::DecomposingNormalizerBorrowed;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_js::json::Object;
use sb_js::json::Value;
use sb_js::number::to_fixed;
use sb_js::path::extname;
use sb_js::uri::{SearchParams, encode_uri_component};
use sb_js::{JsString, to_lower_case};
use sb_security::channels::web::instance_access::{
    AccessDecision, InstanceResource, InstanceSurface,
};
use sb_sqlite::DbError;

use super::super::super::node_bytes::{base64url, hmac_sha256, random_uuid};
use super::super::super::transport::http::{Request, Response};
use super::super::super::web_attachment_store::AttachmentToStore;
use super::super::session::safe_token_equals;
use super::super::{WebChannel, object, stringify};
use super::static_files::{mime_type, stream_file};
use super::{Handled, NO_CACHE_HEADERS, SECURITY_HEADERS, headers, respond};

/// `/^(?:\/|[A-Za-z]:[\\/])/`.
fn is_local_path(url: &str) -> bool {
    let bytes = url.as_bytes();
    bytes.first() == Some(&b'/')
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

/// A `Content-Disposition` any file name fits in: an ASCII fallback and the exact name.
fn content_disposition(kind: &str, name: &str) -> String {
    let decomposed = DecomposingNormalizerBorrowed::new_nfkd().normalize(name);
    let fallback: String = decomposed
        .encode_utf16()
        .filter(|unit| !(0x300..=0x36f).contains(unit))
        .map(|unit| match u8::try_from(unit) {
            Ok(b'"' | b'\\') => '_',
            Ok(byte @ 0x20..=0x7e) => char::from(byte),
            _ => '_',
        })
        .collect();
    let fallback = if fallback.is_empty() {
        "download"
    } else {
        &fallback
    };
    // Well-formed text always encodes.
    let encoded = encode_uri_component(&JsString::from(name))
        .unwrap_or_default()
        .replace('\'', "%27")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('*', "%2A");
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

impl WebChannel {
    /// Registers a local file or bytes; `None` when the attachment names neither.
    fn register_attachment(
        &self,
        attachment: &Attachment,
        chat_id: &str,
    ) -> Result<Option<String>, DbError> {
        let path = attachment.url.clone().filter(|url| is_local_path(url));
        if path.is_none() && attachment.data.is_none() {
            return Ok(None);
        }
        let chat_id = Some(chat_id).filter(|id| !id.is_empty());
        // The owner goes on the row, so that the link means the same after a restart.
        let owner_profile_id = chat_id.and_then(|chat_id| self.chat_owner_profile_id(chat_id));
        self.0
            .attachment_store
            .register(&AttachmentToStore {
                name: attachment.name.to_string_lossy(),
                mime_type: attachment.mime_type.clone().filter(|m| !m.is_empty()),
                path,
                data: attachment.data.clone(),
                chat_id: chat_id.map(str::to_owned),
                owner_profile_id,
            })
            .map(Some)
    }

    /// The identity behind a chat, when it is one this channel issued.
    fn chat_owner_profile_id(&self, chat_id: &str) -> Option<String> {
        let live = self
            .0
            .clients
            .borrow()
            .get(chat_id)
            .map(|client| client.profile_id.borrow().clone());
        live.or_else(|| {
            let key = chat_id.to_owned();
            self.0.profile_by_chat.borrow_mut().get(&key).cloned()
        })
        .filter(|id| !id.is_empty() && self.is_issued_profile_id(id))
    }

    /// The HMAC that binds a token to the identity it was delivered to.
    fn attachment_link_signature(&self, token: &str, profile_id: &str) -> Result<String, DbError> {
        let cached = self.0.link_scope_key.borrow().clone();
        let key = match cached {
            Some(key) => key,
            None => {
                let key = self.0.attachment_store.link_scope_key()?;
                *self.0.link_scope_key.borrow_mut() = Some(key.clone());
                key
            }
        };
        let signed = format!("{token}\u{0}{profile_id}");
        Ok(base64url(&hmac_sha256(&key, signed.as_bytes())))
    }

    /// The original's test calls the private method.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_attachment_link_signature(
        &self,
        token: &str,
        profile_id: &str,
    ) -> Result<String, DbError> {
        self.attachment_link_signature(token, profile_id)
    }

    /// `?v=…`, which proves who owns the token: an `<img src>` cannot carry a header.
    fn attachment_link_suffix(&self, token: &str) -> Result<String, DbError> {
        let owner = self.0.attachment_store.owner_profile_id_of(token)?;
        Ok(match owner.filter(|owner| !owner.is_empty()) {
            Some(owner) => format!("?v={}", self.attachment_link_signature(token, &owner)?),
            None => String::new(),
        })
    }

    /// `sendAttachment`: registers the file and sends its link.
    pub(in super::super) fn deliver_attachment(
        &self,
        chat_id: &str,
        attachment: Attachment,
    ) -> Result<(), DbError> {
        let name = &attachment.name;
        let Some(token) = self.register_attachment(&attachment, chat_id)? else {
            let mut text = JsString::from("[Attachment: ");
            text.push(name);
            text.push_str(" — not deliverable: it names neither a local file nor bytes]");
            self.send_to_client(chat_id, super::super::delivery::text_frame("text", text));
            return Ok(());
        };
        let href = format!(
            "/attachments/{token}{}",
            self.attachment_link_suffix(&token)?
        );
        let size = attachment.size.map_or_else(String::new, |size| {
            format!(" ({} KB)", to_fixed(size / 1024.0, 0).unwrap_or_default())
        });
        let kind = if attachment.r#type == AttachmentType::Image {
            "image"
        } else {
            "file"
        };
        // The fallback rendering of the structured fields.
        let link = |open: &str, close: String| {
            let mut text = JsString::from(open);
            text.push(name);
            text.push_str(&close);
            text
        };
        let text = if kind == "image" {
            let mut text = link("![", format!("]({href})\n["));
            text.push(name);
            text.push_str(&format!("]({href}){size}"));
            text
        } else {
            link("📎 [", format!("]({href}){size}"))
        };
        let mut frame = Object::new();
        frame.insert("type", "attachment");
        frame.insert("messageId", random_uuid());
        frame.insert("name", name.clone());
        frame.insert("href", href);
        frame.insert("kind", kind);
        if let Some(mime) = attachment.mime_type.as_deref().filter(|m| !m.is_empty()) {
            frame.insert("mimeType", mime);
        }
        if let Some(size) = attachment.size {
            frame.insert("sizeBytes", size);
        }
        frame.insert("text", text);
        self.send_to_client(chat_id, Value::Object(frame));
        Ok(())
    }

    /// Who may GET an attachment: the owner on the row, proven by the signed link or by the
    /// profile headers.
    fn decide_attachment_access(
        &self,
        req: &Request,
        token: &str,
        query: &str,
    ) -> Result<AccessDecision, DbError> {
        let facts = self.instance_facts();
        let owner = self.0.attachment_store.owner_profile_id_of(token)?;
        let verified = self.verified_header_profile(req)?;
        let params = SearchParams::parse(query);
        let presented = params.get("v").unwrap_or_default();
        let signature_names_owner = match owner.as_deref() {
            Some(owner) if !presented.is_empty() => {
                safe_token_equals(presented, &self.attachment_link_signature(token, owner)?)
            }
            _ => false,
        };
        let actor_id = verified.or_else(|| owner.clone().filter(|_| signature_names_owner));
        let actor = self.actor_for(actor_id.as_deref(), None, &facts);
        let resource = owner
            .filter(|owner| !owner.is_empty())
            .map(|owner| InstanceResource {
                profile_id: Some(owner),
                chat_id: None,
            });
        Ok(self.decide(
            InstanceSurface::AttachmentRead,
            &actor,
            resource.as_ref(),
            Some(token),
            &facts,
        ))
    }

    /// `GET /attachments/<token>`.
    pub(super) async fn serve_attachment(
        &self,
        res: &Response,
        token: &str,
        query: &str,
        req: &Request,
    ) -> Handled {
        let not_found = || {
            let head = headers(&[&SECURITY_HEADERS, &[("Content-Type", "text/plain")]]);
            respond(res, 404, &head, b"Not Found")
        };
        let access = self.decide_attachment_access(req, token, query)?;
        if !access.allowed {
            // 403, not 404: the refusal names the identity refused.
            let head = headers(&[
                &SECURITY_HEADERS,
                &[("Content-Type", "application/json")],
                &NO_CACHE_HEADERS,
            ]);
            let body = object([
                ("error", "Forbidden".into()),
                ("reason", access.reason.into()),
                ("surface", access.surface.as_str().into()),
                ("code", access.code.as_str().into()),
            ]);
            return respond(res, 403, &head, stringify(&body).as_bytes());
        }
        let Some(entry) = self.0.attachment_store.get(token)? else {
            return not_found();
        };
        let content_type = entry.mime_type.clone().unwrap_or_else(|| {
            mime_type(&to_lower_case(extname(&entry.name)))
                .unwrap_or("application/octet-stream")
                .to_owned()
        });
        let kind = if content_type.starts_with("image/") {
            "inline"
        } else {
            "attachment"
        };
        let disposition = content_disposition(kind, &entry.name);
        let head = |length: String| {
            headers(&[
                &SECURITY_HEADERS,
                &[
                    ("Content-Type", &content_type),
                    ("Content-Length", &length),
                    ("Content-Disposition", &disposition),
                ],
                &NO_CACHE_HEADERS,
            ])
        };
        if let Some(data) = &entry.data {
            return respond(res, 200, &head(data.len().to_string()), data);
        }
        // Served from the one descriptor whose size and digest were checked.
        if let Some(open) = self.0.attachment_store.open_stored_file(&entry) {
            let length = sb_js::number::number_to_string(open.size_bytes);
            res.write_head(200, &head(length))?;
            sb_rt::start(stream_file(res.clone(), Ok(open.file))).await;
            return Ok(());
        }
        not_found()
    }
}
