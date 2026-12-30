//! `res.writeHead` and `res.end` as both of this unit's HTTP listeners use them.

use sb_js::JsString;
use sb_js::json::Object;
use sb_security::security::host_validation::{HostRefusalResponse, reject_disallowed_host};

use crate::channels::web::transport::http::Response;

/// `res.writeHead(status, { "Content-Type": contentType }); res.end(body)`.
pub(super) fn answer(res: &Response, status: u16, content_type: &str, body: &str) {
    let head = [("Content-Type".to_owned(), content_type.to_owned())];
    // Constant header values, which a header can hold.
    let _ = res.write_head(status, &head);
    res.end(body.as_bytes());
}

/// The response `rejectDisallowedHost` writes on.
struct Refusal<'a>(&'a Response);

impl HostRefusalResponse for Refusal<'_> {
    fn write_head(&mut self, status: u16, head: Object) {
        let head: Vec<(String, String)> = head
            .iter()
            .map(|(name, value)| {
                let value = value.as_str().map(JsString::to_string_lossy);
                (name.to_string(), value.unwrap_or_default())
            })
            .collect();
        let _ = self.0.write_head(status, &head);
    }

    fn end(&mut self, body: String) {
        self.0.end(body.as_bytes());
    }
}

/// `rejectDisallowedHost(res)`.
pub(super) fn reject_host(res: &Response) {
    reject_disallowed_host(&mut Refusal(res), Object::new());
}
