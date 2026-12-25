//! The SDK's `MessageStream`: server-sent events, the message they add up to, and what
//! `claude.ts` listens to (`text` and `streamEvent`).

use std::io::Write as _;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::StreamCallback;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_net::net::Response;

use super::super::http;
use super::super::jsv::{self, json_parse, prop, type_error};
use super::sdk::{Linked, aborted_error, stream_error};

/// The event names whose data the SDK parses.
const PARSED_EVENTS: &[&str] = &[
    "completion",
    "message_start",
    "message_delta",
    "message_stop",
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
    "message",
    "user.message",
    "user.interrupt",
    "user.tool_confirmation",
    "user.custom_tool_result",
    "user.tool_result",
    "agent.message",
    "agent.thinking",
    "agent.tool_use",
    "agent.tool_result",
    "agent.mcp_tool_use",
    "agent.mcp_tool_result",
    "agent.custom_tool_use",
    "agent.thread_context_compacted",
    "session.status_running",
    "session.status_idle",
    "session.status_rescheduled",
    "session.status_terminated",
    "session.error",
    "session.deleted",
    "session.updated",
    "span.model_request_start",
    "span.model_request_end",
    "span.outcome_evaluation_start",
    "span.outcome_evaluation_ongoing",
    "span.outcome_evaluation_end",
    "user.define_outcome",
    "agent.thread_message_received",
    "agent.thread_message_sent",
    "agent.session_thread_message_received",
    "agent.session_thread_message_sent",
    "session.thread_created",
    "session.thread_status_created",
    "session.thread_status_running",
    "session.thread_status_idle",
    "session.thread_status_rescheduled",
    "session.thread_status_terminated",
];

/// Where the first double line end (`\n\n`, `\r\r`, `\r\n\r\n`) ends.
fn double_newline(bytes: &[u8]) -> Option<usize> {
    (0..bytes.len()).find_map(|at| {
        let rest = &bytes[at..];
        if rest.starts_with(b"\n\n") || rest.starts_with(b"\r\r") {
            Some(at + 2)
        } else {
            rest.starts_with(b"\r\n\r\n").then_some(at + 4)
        }
    })
}

/// The lines of a byte stream and the events they make up.
#[derive(Default)]
struct Events {
    /// Bytes with no double line end yet: none of their lines is read before it comes.
    held: Vec<u8>,
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

type Event = (Option<String>, String);

impl Events {
    /// The line without its end, decoded on its own: each loses a leading byte order mark.
    fn line(&mut self, bytes: &[u8], into: &mut Vec<Event>) {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let line = String::from_utf8_lossy(bytes);
        if line.is_empty() {
            if self.event.as_deref().is_none_or(str::is_empty) && self.data.is_empty() {
                return;
            }
            let data = std::mem::take(&mut self.data).join("\n");
            into.push((self.event.take(), data));
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = line.split_once(':').unwrap_or((&line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
    }

    /// The events the bytes so far complete. `ended`: no more bytes will come.
    fn take(&mut self, chunk: &[u8], ended: bool) -> Vec<Event> {
        self.held.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(end) = double_newline(&self.held) {
            let piece: Vec<u8> = self.held.drain(..end).collect();
            self.lines(&piece, false, &mut events);
        }
        if ended {
            let rest = std::mem::take(&mut self.held);
            self.lines(&rest, true, &mut events);
        }
        events
    }

    /// The lines `piece` completes.
    fn lines(&mut self, piece: &[u8], ended: bool, events: &mut Vec<Event>) {
        self.buffer.extend_from_slice(piece);
        let buffer = std::mem::take(&mut self.buffer);
        let mut from = 0;
        while let Some(found) = buffer[from..]
            .iter()
            .position(|b| *b == b'\n' || *b == b'\r')
        {
            let at = from + found;
            let mut next = at + 1;
            if buffer[at] == b'\r' {
                match buffer.get(next) {
                    Some(b'\n') => next += 1,
                    // The `\n` may still come.
                    None if !ended => break,
                    _ => {}
                }
            }
            self.line(&buffer[from..at], events);
            from = next;
        }
        self.buffer = buffer[from..].to_vec();
        if ended && !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            self.line(&rest, events);
        }
    }
}

/// The message as the events build it up.
#[derive(Default)]
struct Snapshot {
    message: Value,
    /// The partial JSON of the tool input of each content block.
    json_buffers: Vec<(usize, JsString)>,
}

#[derive(Default)]
struct Accumulator {
    current: Option<Snapshot>,
    /// The content and stop reason of the last message that stopped.
    stopped: Option<Object>,
}

/// `value.key`.
fn member<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, AppError> {
    prop(Some(value), key)
}

/// `String(value)`.
fn string_of(value: Option<&Value>) -> JsString {
    value.map_or_else(|| "undefined".into(), jsv::text_of)
}

fn event_type(event: &Value) -> Result<Option<String>, AppError> {
    Ok(member(event, "type")?.and_then(|t| t.as_str().map(|s| s.to_string_lossy())))
}

fn set_member(target: &mut Value, key: &str, value: Option<&Value>) -> Result<(), AppError> {
    match target {
        Value::Object(object) => {
            object.insert(key, value.cloned().unwrap_or(Value::Undefined));
            Ok(())
        }
        Value::Undefined | Value::Null => Err(type_error(format!(
            "Cannot set properties of {} (setting '{key}')",
            if matches!(target, Value::Null) {
                "null"
            } else {
                "undefined"
            }
        ))),
        _ => Ok(()),
    }
}

/// `content.at(index)`: the position it reads, if any.
fn position(content: &[Value], index: Option<&Value>) -> Option<usize> {
    let raw = match index {
        Some(Value::Number(n)) => *n,
        Some(Value::Null) => 0.0,
        Some(Value::String(s)) => sb_js::number::to_number(&s.to_string_lossy()),
        _ => f64::NAN,
    };
    let relative = if raw.is_nan() { 0.0 } else { raw.trunc() };
    let at = if relative < 0.0 {
        relative + content.len() as f64
    } else {
        relative
    };
    (at >= 0.0 && at < content.len() as f64).then_some(at as usize)
}

/// `maybeParseMessage`, for what it throws on content it cannot walk.
fn parsed_message(message: &Value) -> Result<(), AppError> {
    let content = member(message, "content")?;
    let Some(Value::Array(blocks)) = content else {
        prop(content, "map")?;
        return Err(type_error("message.content.map is not a function"));
    };
    for block in blocks {
        member(block, "type")?;
    }
    Ok(())
}

impl Accumulator {
    fn content(message: &mut Value) -> Result<&mut Vec<Value>, AppError> {
        let problem = match message {
            Value::Object(object) => match object.get_mut("content") {
                Some(Value::Array(items)) => return Ok(items),
                Some(Value::Null) => "Cannot read properties of null (reading 'at')",
                Some(Value::Undefined) | None => {
                    "Cannot read properties of undefined (reading 'at')"
                }
                Some(_) => "snapshot.content.at is not a function",
            },
            _ => "Cannot read properties of undefined (reading 'at')",
        };
        Err(type_error(problem.to_owned()))
    }

    /// `#accumulateMessage`.
    fn accumulate(&mut self, event: &Value, kind: Option<&str>) -> Result<(), AppError> {
        if kind == Some("message_start") {
            if self.current.is_some() {
                return Err(AppError::new(
                    "Unexpected event order, got message_start before receiving \"message_stop\""
                        .to_owned(),
                ));
            }
            return Ok(());
        }
        let Some(snapshot) = self.current.as_mut() else {
            return Err(AppError::new(format!(
                "Unexpected event order, got {} before \"message_start\"",
                string_of(member(event, "type")?).to_string_lossy()
            )));
        };
        match kind {
            Some("message_delta") => {
                let delta = member(event, "delta")?.cloned().unwrap_or(Value::Undefined);
                let reason = member(&delta, "stop_reason")?;
                set_member(&mut snapshot.message, "stop_reason", reason)?;
                let usage = member(event, "usage")?.cloned().unwrap_or(Value::Undefined);
                let output = member(&usage, "output_tokens")?.cloned();
                member(&snapshot.message, "usage")?;
                let Value::Object(message) = &mut snapshot.message else {
                    return Ok(());
                };
                if message.get("usage").is_none() {
                    message.insert("usage", Value::Undefined);
                }
                let Some(target) = message.get_mut("usage") else {
                    return Ok(());
                };
                set_member(target, "output_tokens", output.as_ref())?;
                for key in [
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                ] {
                    if let Some(value) = jsv::present(usage.get(key)) {
                        set_member(target, key, Some(value))?;
                    }
                }
            }
            Some("content_block_start") => {
                let block = member(event, "content_block")?.cloned();
                let block = match block {
                    Some(value @ Value::Object(_)) => value,
                    _ => Value::Object(Object::new()),
                };
                match member(&snapshot.message, "content")? {
                    Some(Value::Array(_)) => {}
                    None | Some(Value::Undefined) => {
                        return Err(type_error(
                            "Cannot read properties of undefined (reading 'push')".to_owned(),
                        ));
                    }
                    Some(Value::Null) => {
                        return Err(type_error(
                            "Cannot read properties of null (reading 'push')".to_owned(),
                        ));
                    }
                    Some(_) => {
                        return Err(type_error(
                            "snapshot.content.push is not a function".to_owned(),
                        ));
                    }
                }
                Self::content(&mut snapshot.message)?.push(block);
            }
            Some("content_block_delta") => {
                let index = event.get("index").cloned();
                let content = Self::content(&mut snapshot.message)?;
                let found = position(content, index.as_ref());
                let delta = member(event, "delta")?.cloned().unwrap_or(Value::Undefined);
                let delta_type =
                    member(&delta, "type")?.and_then(|t| t.as_str().map(|s| s.to_string_lossy()));
                // A write goes to `content[event.index]`, which is an element only for a
                // position stated as it is.
                let written = match (&index, found) {
                    (Some(Value::Number(n)), Some(at)) if *n == at as f64 => Some(at),
                    (Some(Value::String(s)), Some(at)) if s.to_string_lossy() == at.to_string() => {
                        Some(at)
                    }
                    _ => None,
                };
                let Some(at) = found else {
                    return Ok(());
                };
                let block = &content[at];
                let block_type = block
                    .get("type")
                    .and_then(|t| t.as_str().map(|s| s.to_string_lossy()));
                let append = |key: &str| {
                    let held = block.get(key);
                    let mut text = if key == "thinking" || jsv::truthy(held) {
                        string_of(held)
                    } else {
                        JsString::from("")
                    };
                    text.push(&string_of(delta.get(key)));
                    text
                };
                let updated = match (delta_type.as_deref(), block_type.as_deref()) {
                    (Some("text_delta"), Some("text")) => Some(("text", append("text").into())),
                    (Some("thinking_delta"), Some("thinking")) => {
                        Some(("thinking", append("thinking").into()))
                    }
                    (Some("signature_delta"), Some("thinking")) => Some((
                        "signature",
                        delta.get("signature").cloned().unwrap_or(Value::Undefined),
                    )),
                    (Some("input_json_delta"), Some("tool_use" | "server_tool_use")) => {
                        let mut buffer = snapshot
                            .json_buffers
                            .iter()
                            .find(|(i, _)| *i == at)
                            .map(|(_, b)| b.clone())
                            .unwrap_or_else(|| JsString::from(""));
                        buffer.push(&string_of(delta.get("partial_json")));
                        let input = if buffer.is_empty() {
                            None
                        } else {
                            Some(partial_parse(&buffer)?)
                        };
                        if let Some(at) = written {
                            snapshot.json_buffers.retain(|(i, _)| *i != at);
                            snapshot.json_buffers.push((at, buffer));
                        }
                        input.map(|input| ("input", input))
                    }
                    _ => None,
                };
                if let (Some(at), Some((key, value))) = (written, updated)
                    && let Value::Object(object) = &mut content[at]
                {
                    object.insert(key, value);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `#addStreamEvent`: the message, then the listeners.
    fn add(&mut self, event: &Value, on_chunk: &StreamCallback) -> Result<(), AppError> {
        let kind = event_type(event)?;
        let kind = kind.as_deref();
        self.accumulate(event, kind)?;
        if kind != Some("message_start") {
            on_chunk(JsString::from(""));
        }
        match kind {
            Some("content_block_delta") => {
                let Some(snapshot) = self.current.as_mut() else {
                    return Ok(());
                };
                let content = Self::content(&mut snapshot.message)?;
                let last = content.last().cloned().unwrap_or(Value::Undefined);
                let delta = member(event, "delta")?.cloned().unwrap_or(Value::Undefined);
                let delta_type =
                    member(&delta, "type")?.and_then(|t| t.as_str().map(|s| s.to_string_lossy()));
                if matches!(
                    delta_type.as_deref(),
                    Some(
                        "text_delta"
                            | "citations_delta"
                            | "input_json_delta"
                            | "thinking_delta"
                            | "signature_delta"
                    )
                ) {
                    let last_type = member(&last, "type")?.and_then(Value::as_str);
                    if delta_type.as_deref() == Some("text_delta")
                        && last_type.is_some_and(|t| t.to_string_lossy() == "text")
                    {
                        on_chunk(string_of(delta.get("text")));
                    }
                }
            }
            Some("content_block_stop") => {
                if let Some(snapshot) = self.current.as_ref() {
                    // `messageSnapshot.content.at(-1)`, which a string has too.
                    let content = member(&snapshot.message, "content")?;
                    if !matches!(content, Some(Value::String(_) | Value::Array(_))) {
                        prop(content, "at")?;
                        return Err(type_error("messageSnapshot.content.at is not a function"));
                    }
                }
            }
            Some("message_stop") => {
                if let Some(snapshot) = self.current.as_ref() {
                    parsed_message(&snapshot.message)?;
                    self.stopped = snapshot.message.as_object().cloned();
                }
            }
            Some("message_start") => {
                let message = member(event, "message")?.cloned();
                self.current = message
                    .filter(|m| jsv::truthy(Some(m)))
                    .map(|message| Snapshot {
                        message,
                        json_buffers: Vec::new(),
                    });
            }
            _ => {}
        }
        Ok(())
    }

    /// `#endRequest`, then `finalMessage()`.
    fn finish(self) -> Result<Value, AppError> {
        let Some(snapshot) = self.current else {
            return Err(AppError::new(
                "request ended without sending any chunks".to_owned(),
            ));
        };
        parsed_message(&snapshot.message)?;
        let Some(mut message) = self.stopped else {
            return Err(AppError::new(
                "stream ended without producing a Message with role=assistant".to_owned(),
            ));
        };
        // The usage object is shared with the snapshot: a later delta shows in it.
        if let Some(usage) = snapshot.message.get("usage") {
            message.insert("usage", usage.clone());
        }
        Ok(Value::Object(message))
    }
}

/// Every event of the response, then the message.
async fn consume(
    response: &Response,
    link: &Linked,
    on_chunk: &StreamCallback,
) -> Result<Value, AppError> {
    let Some(body) = &response.body else {
        return Err(AppError::new(
            "Attempted to iterate over a response with no body".to_owned(),
        ));
    };
    let mut events = Events::default();
    let mut accumulator = Accumulator::default();
    loop {
        let signal = link.controller.signal();
        let (chunk, ended) = match http::read(body, Some(signal)).await {
            Ok(Some(chunk)) => (chunk, false),
            Ok(None) => (Vec::new(), true),
            Err(thrown) => {
                let error = AppError::from(thrown);
                // An abort ends the iteration quietly; the check after it reports it.
                if error.name == "AbortError" {
                    break;
                }
                return Err(AppError::new(error.message));
            }
        };
        for (name, data) in events.take(&chunk, ended) {
            match name.as_deref() {
                Some("error") => return Err(stream_error(&data)),
                Some(name) if PARSED_EVENTS.contains(&name) => {
                    let event = json_parse(&data).map_err(|error| {
                        // The SDK's logger writes to the console.
                        let _ = writeln!(
                            std::io::stderr(),
                            "Could not parse message into JSON: {data}"
                        );
                        AppError::new(error.message)
                    })?;
                    accumulator
                        .add(&event, on_chunk)
                        .map_err(|error| AppError::new(error.message))?;
                }
                _ => {}
            }
        }
        if ended {
            break;
        }
    }
    if link.aborted() {
        return Err(aborted_error());
    }
    accumulator.finish()
}

/// `for await (const event of stream)` and `finalMessage()`. A stream left early is closed.
pub(crate) async fn final_message(
    response: Response,
    link: &Linked,
    on_chunk: &StreamCallback,
) -> Result<Value, AppError> {
    let result = consume(&response, link, on_chunk).await;
    if result.is_err()
        && let Some(body) = &response.body
    {
        drop(body.cancel());
    }
    result
}

#[derive(Clone, Copy, PartialEq)]
enum Token {
    Brace,
    Paren,
    Separator,
    Delimiter,
    Text,
    Number,
    Name,
}

type Tokens = Vec<(Token, Vec<u16>)>;

fn tokenize(input: &[u16]) -> Tokens {
    let is =
        |unit: Option<&u16>, set: &str| unit.is_some_and(|u| set.encode_utf16().any(|s| s == *u));
    let digit = |u: &u16| (u16::from(b'0')..=u16::from(b'9')).contains(u);
    let letter = |u: &u16| u8::try_from(*u).is_ok_and(|b| b.is_ascii_alphabetic());
    let mut tokens = Tokens::new();
    let mut current = 0;
    while current < input.len() {
        let unit = input[current];
        let punctuation = match char::from_u32(unit.into()) {
            Some('\\') => {
                current += 1;
                continue;
            }
            Some('{' | '}') => Some(Token::Brace),
            Some('[' | ']') => Some(Token::Paren),
            Some(':') => Some(Token::Separator),
            Some(',') => Some(Token::Delimiter),
            _ => None,
        };
        if let Some(kind) = punctuation {
            tokens.push((kind, vec![unit]));
            current += 1;
        } else if unit == u16::from(b'"') {
            let mut value = Vec::new();
            let mut dangling = false;
            current += 1;
            while input.get(current) != Some(&u16::from(b'"')) {
                if current >= input.len() {
                    dangling = true;
                    break;
                }
                if input[current] == u16::from(b'\\') {
                    current += 1;
                    if current >= input.len() {
                        dangling = true;
                        break;
                    }
                    value.push(u16::from(b'\\'));
                }
                value.push(input[current]);
                current += 1;
            }
            current += 1;
            if !dangling {
                tokens.push((Token::Text, value));
            }
        } else if char::from_u32(unit.into()).is_some_and(sb_js::is_js_space) {
            current += 1;
        } else if digit(&unit) || unit == u16::from(b'-') || unit == u16::from(b'.') {
            let mut value = Vec::new();
            if unit == u16::from(b'-') {
                value.push(unit);
                current += 1;
            }
            while let Some(next) = input.get(current) {
                let sign = is(Some(next), "-+") && is(value.last(), "eE");
                if !(digit(next) || is(Some(next), ".eE") || sign) {
                    break;
                }
                value.push(*next);
                current += 1;
            }
            tokens.push((Token::Number, value));
        } else if letter(&unit) {
            let mut value = Vec::new();
            while let Some(next) = input.get(current).filter(|u| letter(u)) {
                value.push(*next);
                current += 1;
            }
            let word = String::from_utf16_lossy(&value);
            if word == "true" || word == "false" || word == "null" {
                tokens.push((Token::Name, value));
            } else {
                current += 1;
            }
        } else {
            current += 1;
        }
    }
    tokens
}

fn strip(tokens: &mut Tokens) {
    while let Some((kind, value)) = tokens.last() {
        let drop_last = match kind {
            Token::Separator | Token::Delimiter => true,
            Token::Number | Token::Text => {
                let unfinished = *kind == Token::Number
                    && value
                        .last()
                        .is_some_and(|u| ".-+eE".encode_utf16().any(|s| s == *u));
                unfinished
                    || tokens.len().checked_sub(2).is_some_and(|i| {
                        let (kind, value) = &tokens[i];
                        *kind == Token::Delimiter
                            || (*kind == Token::Brace && value.first() == Some(&u16::from(b'{')))
                    })
            }
            _ => false,
        };
        if !drop_last {
            return;
        }
        tokens.pop();
    }
}

/// The vendored `partialParse`: close what is open, then `JSON.parse`.
fn partial_parse(input: &JsString) -> Result<Value, AppError> {
    let units: Vec<u16> = input.units().to_vec();
    let mut tokens = tokenize(&units);
    strip(&mut tokens);
    let mut tail: Vec<u8> = Vec::new();
    for (kind, value) in &tokens {
        let open = value.first();
        let (opening, closing) = match kind {
            Token::Brace => (b'{', b'}'),
            Token::Paren => (b'[', b']'),
            _ => continue,
        };
        if open == Some(&u16::from(opening)) {
            tail.push(closing);
        } else if let Some(at) = tail.iter().rposition(|c| *c == closing) {
            tail.remove(at);
        } else {
            // `splice(-1, 1)` takes the last one.
            tail.pop();
        }
    }
    let mut output = Vec::new();
    for (kind, value) in &tokens {
        if *kind == Token::Text {
            output.push(u16::from(b'"'));
            output.extend_from_slice(value);
            output.push(u16::from(b'"'));
        } else {
            output.extend_from_slice(value);
        }
    }
    output.extend(tail.iter().rev().map(|c| u16::from(*c)));
    json_parse(&JsString::from_units(output).to_string_lossy())
}
