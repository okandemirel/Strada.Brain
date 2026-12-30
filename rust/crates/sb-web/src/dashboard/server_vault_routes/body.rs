//! The vault routes' own body reader, which is not the shared one: a bad body is `{}`.

use sb_js::json::{self, Object, Value};

use crate::channels::web::transport::http::{Body, BodyEvent, Response};

/// 4 KiB is enough for a search query.
const MAX_BODY_BYTES: usize = 4096;

/// The plain object a body holds, else `{}`. `Err` when the upload stops early.
pub(super) async fn read_json_body(body: &Body, res: &Response) -> Result<Object, ()> {
    let mut bytes = Vec::new();
    loop {
        match body.next().await {
            BodyEvent::Data(chunk) => {
                if bytes.len() + chunk.len() > MAX_BODY_BYTES {
                    // `req.destroy()` takes the socket.
                    res.destroy();
                    return Ok(Object::new());
                }
                bytes.extend_from_slice(&chunk);
            }
            BodyEvent::End => break,
            BodyEvent::Error => return Err(()),
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut parsed = json::parse(&text).unwrap_or_default();
    Ok(match &mut parsed {
        Value::Object(object) => std::mem::take(object),
        _ => Object::new(),
    })
}
