//! `agents/recall-ledger.ts`: what a run's memory refreshes recalled, kept so that it reaches
//! every model call of the run, and kept out of what memory stores.

use std::rc::Rc;

use sb_js::json::Value;
use sb_js::{JsError, JsString, Regex};

use super::message::{
    Message, cannot_read, content, has_length, interpolated, is, member, no_method, nullish,
    property, role_is, spread, trimmed_len, type_error, user,
};
use super::turn_context::append_to_last_user_turn;

/// What the ledger keeps for restoring, in characters.
pub const RECALL_LEDGER_MAX_CHARS: usize = 24_000;

const START: &str = "<!-- strada:recall ";
const END: &str = "<!-- /strada:recall ";
const CLOSE: &str = " -->";

thread_local! {
    /// A marked recall, its key captured: from its start marker to its end marker, or to the end
    /// of the text when compaction cut it.
    static MARKED_RECALL: std::cell::RefCell<Regex> = std::cell::RefCell::new(
        Regex::new(
            r"\n*<!-- strada:recall ([^\s>]+) -->[\s\S]*?(?:<!-- \/strada:recall [^\s>]+ -->|$)",
            "g",
        )
        .expect("the original's pattern"),
    );
}

#[derive(Clone)]
struct Recall {
    key: JsString,
    block: JsString,
}

/// Every text the model reads in `messages`: string contents and text blocks.
fn texts_of(messages: &[Message]) -> impl Iterator<Item = &Value> {
    messages.iter().flat_map(|message| {
        let held = content(message);
        let (alone, blocks) = match held {
            Value::String(_) => (Some(held), &[][..]),
            Value::Array(blocks) => (None, blocks.as_slice()),
            _ => (None, &[][..]),
        };
        alone.into_iter().chain(
            blocks
                .iter()
                .filter(|b| is(b, "type", "text"))
                .map(|b| property(b, "text")),
        )
    })
}

/// Put `text` at the end of the history: on its last user turn, or as a user turn of its own when
/// the history is empty or ends on an assistant turn that awaits no tool result. False, and
/// nothing changed, otherwise.
fn append_to_history(messages: &mut Vec<Message>, text: &JsString) -> Result<bool, JsError> {
    if append_to_last_user_turn(messages, text)? {
        return Ok(true);
    }
    if let Some(last) = messages.last() {
        let calls = member(last, "tool_calls");
        if !role_is(last, "assistant") {
            return Ok(false);
        }
        if matches!(calls, Value::Null) {
            return Err(cannot_read(calls, "length"));
        }
        if has_length(calls) {
            return Ok(false);
        }
    }
    messages.push(user(text.clone()));
    Ok(true)
}

/// Append to the end of `messages` each of `recalls` it no longer holds, oldest first. Returns how
/// many it put back.
fn append_missing(messages: &mut Vec<Message>, recalls: &[Recall]) -> Result<usize, JsError> {
    if recalls.is_empty() {
        return Ok(0);
    }
    let mut held = JsString::new();
    for (index, text) in texts_of(messages).enumerate() {
        if index > 0 {
            held.push_str("\n");
        }
        if !nullish(text) {
            held.push(&interpolated(text)?);
        }
    }
    let missing: Vec<&Recall> = recalls
        .iter()
        .filter(|r| {
            let mut marker = JsString::from(START);
            marker.push(&r.key);
            marker.push_str(CLOSE);
            held.index_of(&marker, 0).is_none()
        })
        .collect();
    if missing.is_empty() {
        return Ok(0);
    }
    let mut blocks = JsString::new();
    for (index, recall) in missing.iter().enumerate() {
        if index > 0 {
            blocks.push_str("\n\n");
        }
        blocks.push(&recall.block);
    }
    Ok(if append_to_history(messages, &blocks)? {
        missing.len()
    } else {
        0
    })
}

/// `randomUUID().slice(0, 8)`: eight random hexadecimal digits.
fn run_token() -> String {
    let mut bytes = [0_u8; 4];
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub struct RecallLedger {
    run_token: String,
    count: u64,
    recalls: Vec<Recall>,
    max_chars: usize,
}

impl Default for RecallLedger {
    fn default() -> Self {
        Self::new(RECALL_LEDGER_MAX_CHARS)
    }
}

impl RecallLedger {
    pub fn new(max_chars: usize) -> Self {
        Self {
            run_token: run_token(),
            count: 0,
            recalls: Vec::new(),
            max_chars,
        }
    }

    /// The run token a recording had.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_run_token(max_chars: usize, run_token: &str) -> Self {
        Self {
            run_token: run_token.to_owned(),
            ..Self::new(max_chars)
        }
    }

    /// Mark `recall`, keep it, and append it to the end of `messages` (the turn the loop is about
    /// to send). When it cannot go there, the next restore puts it in.
    pub fn add(&mut self, messages: &mut Vec<Message>, recall: &JsString) -> Result<(), JsError> {
        self.count += 1;
        let key = JsString::from(format!("{}#{}", self.run_token, self.count));
        let mut block = JsString::from(START);
        block.push(&key);
        block.push_str(CLOSE);
        block.push_str("\n");
        block.push(recall);
        block.push_str("\n");
        block.push_str(END);
        block.push(&key);
        block.push_str(CLOSE);
        self.recalls.push(Recall {
            key,
            block: block.clone(),
        });
        let mut total: usize = self.recalls.iter().map(|r| r.block.len()).sum();
        while self.recalls.len() > 1 && total > self.max_chars {
            total -= self.recalls.remove(0).block.len();
        }
        append_to_history(messages, &block)?;
        Ok(())
    }

    /// Append to the end of `messages` every kept recall it no longer holds. Returns how many it
    /// restored.
    pub fn restore(&mut self, messages: &mut Vec<Message>) -> Result<usize, JsError> {
        append_missing(messages, &self.recalls)
    }
}

/// Put back on the end of `compacted` every marked recall `history` held and `compacted` no
/// longer does, for a compaction run where the run's ledger is not at hand. Returns how many.
pub fn keep_recalls(history: &[Message], compacted: &mut Vec<Message>) -> Result<usize, JsError> {
    // A `Map`: a key seen again keeps its place and takes the newer block.
    let mut recalls: Vec<Recall> = Vec::new();
    for text in texts_of(history) {
        let Value::String(text) = text else {
            return Err(if nullish(text) {
                cannot_read(text, "matchAll")
            } else {
                type_error("text.matchAll is not a function or its return value is not iterable")
            });
        };
        let found = MARKED_RECALL
            .with_borrow_mut(|re| sb_js::jsre::match_all(text.units(), re.engine()))?;
        for found in found {
            let group = |i| found.group(text.units(), i).map(<[u16]>::to_vec);
            let (Some(whole), Some(key)) = (group(0), group(1)) else {
                continue;
            };
            let key = JsString::from_units(key);
            let mut end = JsString::from(END);
            end.push(&key);
            end.push_str(CLOSE);
            // A recall an earlier compaction cut is closed again.
            let from = whole
                .iter()
                .position(|&u| u != u16::from(b'\n'))
                .unwrap_or(whole.len());
            let mut block = JsString::from_units(whole.get(from..).unwrap_or_default().to_vec());
            if !block.units().ends_with(end.units()) {
                block.push_str("\n");
                block.push(&end);
            }
            match recalls.iter_mut().find(|r| r.key == key) {
                Some(held) => held.block = block,
                None => recalls.push(Recall { key, block }),
            }
        }
    }
    append_missing(compacted, &recalls)
}

/// `text.includes(START)`, where `name` is what the original calls the value.
fn includes_start(text: &Value, name: &str) -> Result<bool, JsError> {
    match text {
        Value::String(text) => Ok(text.index_of(&START.into(), 0).is_some()),
        Value::Array(items) => Ok(items
            .iter()
            .any(|item| item.as_str().is_some_and(|s| s == START))),
        other => Err(no_method(other, name, "includes")),
    }
}

/// `text` without its marked recalls.
fn strip_recalls(text: &JsString) -> Result<JsString, JsError> {
    if text.index_of(&START.into(), 0).is_none() {
        return Ok(text.clone());
    }
    let out = MARKED_RECALL
        .with_borrow_mut(|re| sb_js::jsre::try_replace(text.units(), re.engine(), &[]))?;
    Ok(JsString::from_units(out))
}

/// `messages` with every marked recall taken out. A text block left empty is dropped. A message
/// without a recall is returned as it is.
pub fn without_recalled_memory(messages: &[Message]) -> Result<Vec<Message>, JsError> {
    messages
        .iter()
        .map(|message| {
            let blocks = match content(message) {
                Value::String(text) => {
                    let stripped = strip_recalls(text)?;
                    return Ok(if &stripped == text {
                        message.clone()
                    } else {
                        Rc::new(spread(message, "content", Value::String(stripped)))
                    });
                }
                Value::Array(blocks) => blocks,
                _ => return Ok(message.clone()),
            };
            let mut marked = false;
            for block in blocks.iter().filter(|b| is(b, "type", "text")) {
                if includes_start(property(block, "text"), "b.text")? {
                    marked = true;
                    break;
                }
            }
            if !marked {
                return Ok(message.clone());
            }
            let mut kept = Vec::with_capacity(blocks.len());
            let mut listed = false;
            for block in blocks {
                let Some(object) = block.as_object().filter(|_| is(block, "type", "text")) else {
                    kept.push(block.clone());
                    continue;
                };
                let held = property(block, "text");
                let Value::String(text) = held else {
                    // A list gets this far: it has `includes`, and none of what is called next.
                    if includes_start(held, "text")? {
                        return Err(type_error("text.replace is not a function"));
                    }
                    listed = true;
                    continue;
                };
                let stripped = strip_recalls(text)?;
                if trimmed_len(&stripped) > 0 {
                    kept.push(Value::Object(spread(
                        object,
                        "text",
                        Value::String(stripped),
                    )));
                }
            }
            // The original cuts every text before it looks for the empty ones.
            if listed {
                return Err(type_error("b.text.trim is not a function"));
            }
            Ok(Rc::new(spread(message, "content", Value::Array(kept))))
        })
        .collect()
}
