//! Recorded answers, each given once.

use sb_js::json::{self, Value};

use super::{Body, Reply, Request, Responder};
use crate::LoadError;

#[derive(Clone, Debug)]
pub struct Exchange {
    pub method: String,
    /// The request target it answers, query included.
    pub path: String,
    pub reply: Reply,
}

/// Answers each request with the first exchange not yet given that has its method and path.
pub fn script(exchanges: Vec<Exchange>) -> Responder {
    let mut left: Vec<Option<Exchange>> = exchanges.into_iter().map(Some).collect();
    Box::new(move |request: &Request| {
        left.iter_mut()
            .find(|e| {
                e.as_ref()
                    .is_some_and(|e| e.method == request.method && e.path == request.target)
            })
            .and_then(Option::take)
            .map(|e| e.reply)
    })
}

/// A cassette file: `{"exchanges": [{"method", "path", "status"?, "headers"?: {..}, and one of
/// "body": text or JSON, "chunks": [text, ...]; "broken": true cuts the stream}]}`.
pub fn cassette(text: &str) -> Result<Vec<Exchange>, LoadError> {
    let root = json::parse(text).map_err(LoadError::Json)?;
    let exchanges = root
        .get("exchanges")
        .and_then(Value::as_array)
        .ok_or_else(|| LoadError::Shape("no \"exchanges\" array".to_owned()))?;
    exchanges.iter().enumerate().map(exchange).collect()
}

fn exchange((i, value): (usize, &Value)) -> Result<Exchange, LoadError> {
    let bad = |what: &str| LoadError::Shape(format!("exchange {i}: {what}"));
    let string = |value: &Value| value.as_str().map(|s| s.to_string_lossy());
    let field = |name: &str| value.get(name).and_then(string);
    let status = match value.get("status") {
        None => 200,
        Some(status) => status
            .as_number()
            .filter(|n| (100.0..600.0).contains(n))
            .ok_or_else(|| bad("not a status"))? as u16,
    };
    let mut headers = Vec::new();
    if let Some(Value::Object(given)) = value.get("headers") {
        for (name, text) in given.iter() {
            let text = string(text).ok_or_else(|| bad("a header that is not text"))?;
            headers.push((name.to_string_lossy(), text));
        }
    }
    let body = match (value.get("body"), value.get("chunks")) {
        (Some(body), None) => Body::Whole(match string(body) {
            Some(text) => text.into_bytes(),
            None => json::stringify(body).map_err(LoadError::Json)?.into_bytes(),
        }),
        (None, Some(chunks)) => {
            let pieces = chunks
                .as_array()
                .ok_or_else(|| bad("chunks that are not a list"))?
                .iter()
                .map(|c| string(c).map(String::into_bytes))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| bad("a chunk that is not text"))?;
            if value.get("broken").and_then(Value::as_bool) == Some(true) {
                Body::Broken(pieces)
            } else {
                Body::Stream(pieces)
            }
        }
        _ => return Err(bad("wants one of \"body\" and \"chunks\"")),
    };
    Ok(Exchange {
        method: field("method").ok_or_else(|| bad("no method"))?,
        path: field("path").ok_or_else(|| bad("no path"))?,
        reply: Reply {
            status,
            headers,
            body,
        },
    })
}
