//! `dashboard/json-body.ts`: the bounded JSON request-body reader of the dashboard routes.
//! The bytes are kept as bytes and decoded once, at the end.

use sb_js::json::{self, Value};

use super::server_types::send_json_error;
use crate::channels::web::transport::http::{Body, BodyEvent, Response};

/// Parse the request body as JSON, at most `max_bytes` of it. Answers 413, 400 or an
/// unreadable body itself and gives `None`; an empty body is `{}`.
pub async fn read_json_body(body: &Body, res: &Response, max_bytes: usize) -> Option<Value> {
    let mut bytes = Vec::new();
    loop {
        match body.next().await {
            BodyEvent::Data(chunk) => {
                if bytes.len() + chunk.len() > max_bytes {
                    // `req.destroy()` takes the socket, so the answer goes nowhere.
                    res.destroy();
                    send_json_error(res, 413, "Request body too large");
                    return None;
                }
                bytes.extend_from_slice(&chunk);
            }
            BodyEvent::End => break,
            BodyEvent::Error => {
                send_json_error(res, 400, "Request body could not be read");
                return None;
            }
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    match json::parse(if text.is_empty() { "{}" } else { &text }) {
        Ok(value) => Some(value),
        Err(_) => {
            send_json_error(res, 400, "Invalid JSON body");
            None
        }
    }
}
