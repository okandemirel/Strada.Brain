//! Shortening a turn until it fits: its oldest images first, then its payloads.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::{Object, Value};
use sb_js::{JsError, Regex};

use crate::agents::message::{
    Message, cannot_read, content, is, nullish, object, property, spread, stack_overflow,
};

use super::model::{DEPTH, blocks, estimate_tokens, string_of};
use super::stages::{compact_tool_input, with_call_inputs};

const TRUNCATION_MARKER: &str = "\n[… truncated to fit the context window]";

fn cut_text(value: &Value, ratio: f64) -> Result<Value, JsError> {
    if ratio >= 1.0 {
        return Ok(value.clone());
    }
    let text = string_of(value)?;
    let length = text.len() as f64;
    let keep = ((length * ratio).floor() - sb_js::len16(TRUNCATION_MARKER) as f64).max(0.0);
    if keep >= length {
        return Ok(value.clone());
    }
    let mut out = text.slice(0, Some(keep as i64));
    out.push_str(TRUNCATION_MARKER);
    Ok(Value::String(out))
}

/// Stands in for an image removed from a pinned turn, in the image's own place.
pub fn image_note(position: usize, total: usize) -> String {
    format!("[image {position} of {total} removed to fit the context window]")
}

thread_local! {
    static IMAGE_NOTE: RefCell<Regex> = RefCell::new(
        Regex::new(r"^\[image \d+ of \d+ removed to fit the context window\]$", "")
            .expect("the original's pattern"),
    );
}

/// The blocks of an array `tool_result`, or of a message, as `reduce` and `map` take them.
fn inner_blocks(value: &Value) -> Result<&[Value], JsError> {
    match value {
        Value::Array(blocks) => Ok(blocks),
        other if nullish(other) => Err(cannot_read(other, "map")),
        _ => Err(crate::agents::message::type_error(
            "b.content.map is not a function",
        )),
    }
}

fn images_in(blocks: &[Value], depth: usize) -> Result<usize, JsError> {
    if depth > DEPTH {
        return Err(stack_overflow());
    }
    let mut count = 0;
    for block in blocks {
        if nullish(block) {
            return Err(cannot_read(block, "type"));
        }
        if is(block, "type", "image") {
            count += 1;
        } else if is(block, "type", "tool_result") {
            let held = property(block, "content");
            if !matches!(held, Value::String(_)) {
                count += images_in(inner_blocks(held)?, depth + 1)?;
            }
        }
    }
    Ok(count)
}

/// Images of a group in reading order, the ones inside an array `tool_result` included.
fn count_images(messages: &[Message]) -> Result<usize, JsError> {
    let mut count = 0;
    for message in messages {
        if !matches!(content(message), Value::String(_)) {
            count += images_in(blocks(message, "reduce")?, 0)?;
        }
    }
    Ok(count)
}

struct Replacing {
    drop: usize,
    total: usize,
    ordinal: usize,
}

impl Replacing {
    fn visit(&mut self, block: &Value) -> Result<Value, JsError> {
        if nullish(block) {
            return Err(cannot_read(block, "type"));
        }
        if is(block, "type", "image") {
            self.ordinal += 1;
            if self.ordinal <= self.drop {
                return Ok(crate::agents::message::text_block(image_note(
                    self.ordinal,
                    self.total,
                )));
            }
        } else if is(block, "type", "tool_result")
            && let Some(held) = block.as_object()
        {
            let inner = property(block, "content");
            if !matches!(inner, Value::String(_)) {
                let replaced = inner_blocks(inner)?
                    .iter()
                    .map(|b| self.visit(b))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(Value::Object(spread(
                    held,
                    "content",
                    Value::Array(replaced),
                )));
            }
        }
        Ok(block.clone())
    }
}

/// Replace the group's oldest `drop` images by their notes.
fn replace_oldest_images(messages: &[Message], drop: usize) -> Result<Vec<Message>, JsError> {
    let mut replacing = Replacing {
        drop,
        total: count_images(messages)?,
        ordinal: 0,
    };
    messages
        .iter()
        .map(|message| {
            if matches!(content(message), Value::String(_)) {
                return Ok(message.clone());
            }
            let replaced = blocks(message, "map")?
                .iter()
                .map(|b| replacing.visit(b))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Rc::new(spread(message, "content", Value::Array(replaced))))
        })
        .collect()
}

/// As few of the oldest images as the group needs to fit, all of them when that is not enough.
fn drop_oldest_images(messages: &[Message], max_tokens: f64) -> Result<Vec<Message>, JsError> {
    let total = count_images(messages)?;
    let mut current = messages.to_vec();
    let mut drop = 1;
    while drop <= total && estimate_tokens(&current, 0.0)? > max_tokens {
        current = replace_oldest_images(messages, drop)?;
        drop += 1;
    }
    Ok(current)
}

/// A tool input shortened with its payloads; `{}` at the floor.
fn shrink_tool_input(input: &Value, ratio: f64) -> Result<Value, JsError> {
    if ratio <= 0.0 {
        return Ok(Value::Object(Object::new()));
    }
    compact_tool_input(input)
}

fn shrink_block(block: &Value, ratio: f64, depth: usize) -> Result<Value, JsError> {
    if nullish(block) {
        return Err(cannot_read(block, "type"));
    }
    if depth > DEPTH {
        return Err(stack_overflow());
    }
    let held = block.as_object().cloned().unwrap_or_else(|| object([]));
    if is(block, "type", "text") {
        let text = property(block, "text");
        if let Some(text) = text.as_str()
            && IMAGE_NOTE.with_borrow_mut(|re| re.test_js(text))?
        {
            return Ok(block.clone());
        }
        let cut = cut_text(text, ratio)?;
        return Ok(Value::Object(spread(&held, "text", cut)));
    }
    if is(block, "type", "tool_use") {
        let input = shrink_tool_input(property(block, "input"), ratio)?;
        return Ok(Value::Object(spread(&held, "input", input)));
    }
    if is(block, "type", "tool_result") {
        let content = match property(block, "content") {
            Value::String(text) => cut_text(&Value::String(text.clone()), ratio)?,
            other => Value::Array(
                inner_blocks(other)?
                    .iter()
                    .map(|inner| shrink_block(inner, ratio, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        };
        return Ok(Value::Object(spread(&held, "content", content)));
    }
    if is(block, "type", "image") {
        return Ok(block.clone());
    }
    // The original's switch has no other case and gives `undefined` back.
    Ok(Value::Undefined)
}

/// Shorten every payload of a group by the same ratio. Ratio 0 is the floor.
fn shrink_group(messages: &[Message], ratio: f64) -> Result<Vec<Message>, JsError> {
    messages
        .iter()
        .map(|message| {
            let base = with_call_inputs(message, |input| shrink_tool_input(input, ratio))?;
            let shrunk = match content(&base) {
                text @ Value::String(_) => cut_text(text, ratio)?,
                _ => Value::Array(
                    blocks(&base, "map")?
                        .iter()
                        .map(|b| shrink_block(b, ratio, 0))
                        .collect::<Result<Vec<_>, _>>()?,
                ),
            };
            Ok(Rc::new(spread(&base, "content", shrunk)))
        })
        .collect()
}

/// Shrink a group until it fits `max_tokens`: first its oldest images become notes, then a few
/// proportional passes, then the floor.
pub(super) fn shrink_to_tokens(
    messages: &[Message],
    max_tokens: f64,
) -> Result<Vec<Message>, JsError> {
    if estimate_tokens(messages, 0.0)? <= max_tokens {
        return Ok(messages.to_vec());
    }
    let mut current = drop_oldest_images(messages, max_tokens)?;
    for _ in 0..4 {
        let cost = estimate_tokens(&current, 0.0)?;
        if cost <= max_tokens {
            return Ok(current);
        }
        current = shrink_group(&current, (max_tokens / cost) * 0.9)?;
    }
    if estimate_tokens(&current, 0.0)? <= max_tokens {
        Ok(current)
    } else {
        shrink_group(&current, 0.0)
    }
}
