//! The question put to the sender of a chat request, and how long it waits.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::ConfirmationRequest;
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::confirmation_payload::CONFIRMATION_NOT_ANSWERED;
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString, template_string, trim_units};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{AbortSignal, Task, TimerHandle, detach, set_timeout, start, yield_now};
use sb_verify::agents::autonomy::batch_write_gate::BatchOperation;

use crate::re::{fixed, units};

// The button's value, or what a person types for it on a text channel.
fixed!(YES, r"^(?:yes|y|evet|e)$", "i");
fixed!(WHITESPACE_RUN, r"\s+", "g");

/// How long a question may stay open where the channel itself never gives up.
pub const CONFIRMATION_WAIT_LIMIT_MS: f64 = 30.0 * 60_000.0;

/// How many batch operations a confirmation prompt names one by one.
const MAX_BATCH_OPERATIONS_LISTED: usize = 10;
const MAX_BATCH_TARGET_CHARS: usize = 100;
/// The nesting `String(value)` of an input may reach before Node's stack gives out.
const MAX_DEPTH: usize = 3000;

/// Tri-state, so callers can tell a human "No" from "no human was reachable".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteConfirmationOutcome {
    Approved,
    Denied,
    Unavailable,
}

impl WriteConfirmationOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Default)]
struct Waiting {
    limit: Option<TimerHandle>,
    listener: Option<u64>,
}

/// The channel's answer, or "not answered" when the run is cancelled first, the question cannot
/// be put or nobody answers in time. It never rejects.
fn answer_or_none<F>(
    question: impl FnOnce() -> F + 'static,
    signal: Option<AbortSignal>,
) -> Task<JsString>
where
    F: Future<Output = Result<JsString, AppError>> + 'static,
{
    let done: Task<JsString> = Task::pending();
    let not_answered = || JsString::from(CONFIRMATION_NOT_ANSWERED);
    if signal.as_ref().is_some_and(AbortSignal::aborted) {
        done.settle(not_answered());
        return done;
    }
    let waiting = Rc::new(RefCell::new(Waiting::default()));
    let settle: Rc<dyn Fn(JsString)> = {
        let (waiting, signal, done) = (Rc::clone(&waiting), signal.clone(), done.clone());
        Rc::new(move |answer| {
            let taken = std::mem::take(&mut *waiting.borrow_mut());
            if let Some(limit) = taken.limit {
                limit.clear();
            }
            if let (Some(signal), Some(listener)) = (&signal, taken.listener) {
                signal.remove_listener(listener);
            }
            done.settle(answer);
        })
    };
    let limit = {
        let settle = Rc::clone(&settle);
        set_timeout(CONFIRMATION_WAIT_LIMIT_MS, move || {
            settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
        })
    };
    limit.unref();
    waiting.borrow_mut().limit = Some(limit);
    if let Some(signal) = &signal {
        let settle = Rc::clone(&settle);
        let listener = signal.add_listener(move |_| {
            settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
            Ok(())
        });
        waiting.borrow_mut().listener = Some(listener);
    }
    detach("write confirmation", async move {
        // `Promise.resolve().then(question)`.
        yield_now().await;
        // The promise `question` returns is adopted by the one `then` made.
        let pending = start(question());
        yield_now().await;
        let answered = pending.await;
        // The one `then` made settles, then the listener after it runs.
        yield_now().await;
        match answered {
            Ok(answer) => settle(answer),
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error.message);
                let _ = get_logger_safe().warn("Write confirmation could not be asked", Some(meta));
                settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
            }
        }
        Ok(())
    });
    done
}

fn text(value: &str) -> Vec<u16> {
    units(value)
}

/// A template literal from its pieces.
fn joined(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

/// `String(value)`; a property that is not there reads as `undefined`.
fn shown(value: Option<&Value>) -> Result<Vec<u16>, AppError> {
    Ok(match value {
        None => text("undefined"),
        Some(Value::String(s)) => s.units().to_vec(),
        Some(other) => text(
            &template_string(other, &mut DepthGuard::new(MAX_DEPTH)).map_err(|e| {
                let mut error = AppError::new(e.message);
                error.name = "RangeError".to_owned();
                error
            })?,
        ),
    })
}

/// `String(value ?? fallback)`.
fn shown_or(value: Option<&Value>, fallback: &str) -> Result<Vec<u16>, AppError> {
    match value {
        None | Some(Value::Undefined | Value::Null) => Ok(text(fallback)),
        some => shown(some),
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn head(value: &[u16], length: usize) -> &[u16] {
    &value[..value.len().min(length)]
}

/// One batch operation as a prompt line: the tool and what it acts on.
fn describe_batch_operation(op: &Value) -> Result<JsString, AppError> {
    if !matches!(op, Value::Object(_) | Value::Array(_)) {
        return Ok(JsString::from("? (unreadable operation)"));
    }
    let tool = shown_or(op.get("tool"), "?")?;
    let input = op.get("input");
    let field = |key: &str| {
        input
            .and_then(|i| i.get(key))
            .and_then(Value::as_str)
            .map(|s| s.units().to_vec())
    };
    let target = match field("command") {
        Some(command) => Some(command),
        None => match field("old_path") {
            Some(old) => Some(
                [
                    old,
                    text(" → "),
                    field("new_path").unwrap_or_else(|| text("?")),
                ]
                .concat(),
            ),
            None => field("path").or_else(|| field("message")),
        },
    };
    let Some(target) = target else {
        return Ok(JsString::from_units(tool));
    };
    let spaced = sb_js::jsre::replace_all(&target, &mut WHITESPACE_RUN.clone(), &text(" "))
        .map_err(|e| AppError::new(e.message))?;
    let flat = trim_units(&spaced);
    let mut line = [
        tool,
        text(": "),
        head(flat, MAX_BATCH_TARGET_CHARS).to_vec(),
    ]
    .concat();
    if flat.len() > MAX_BATCH_TARGET_CHARS {
        line.extend(text("…"));
    }
    Ok(JsString::from_units(line))
}

/// A prompt for a list of dispatched operations: their counts, then each by what it touches.
fn describe_operations(
    subject: &[u16],
    runner: &[u16],
    ops: &[Value],
) -> Result<(JsString, Vec<u16>), AppError> {
    let mut counts: Vec<(Vec<u16>, usize)> = Vec::new();
    for op in ops {
        let name = match op {
            Value::Object(_) | Value::Array(_) => shown_or(op.get("tool"), "?")?,
            _ => text("?"),
        };
        match counts.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1 += 1,
            None => counts.push((name, 1)),
        }
    }
    let summary = counts
        .iter()
        .map(|(n, c)| [text(&format!("{c}× ")), n.clone()].concat())
        .collect::<Vec<_>>()
        .join(&text(", ")[..]);

    // Counts alone are not informed consent: name what each operation touches, capped.
    let mut listed = Vec::new();
    for op in ops.iter().take(MAX_BATCH_OPERATIONS_LISTED) {
        listed.push([text("- "), describe_batch_operation(op)?.units().to_vec()].concat());
    }
    if ops.len() > MAX_BATCH_OPERATIONS_LISTED {
        listed.push(text(&format!(
            "- …and {} more",
            ops.len() - MAX_BATCH_OPERATIONS_LISTED
        )));
    }
    let or = |fallback: &str| {
        if summary.is_empty() {
            text(fallback)
        } else {
            summary.clone()
        }
    };
    let question = joined(&[
        &text("Confirm "),
        subject,
        &text(&format!(
            " of {} operation{} (",
            ops.len(),
            if ops.len() == 1 { "" } else { "s" }
        )),
        &or("unreadable"),
        &text(")?"),
    ]);
    let mut details = vec![
        [
            text("Running "),
            runner.to_vec(),
            text(": "),
            or("operations could not be read"),
        ]
        .concat(),
    ];
    details.extend(listed);
    Ok((question, details.join(&text("\n")[..])))
}

fn prompt_of(
    tool_name: &str,
    input: &Value,
    chain_operations: Option<&[BatchOperation]>,
) -> Result<(JsString, Vec<u16>), AppError> {
    let tool = text(tool_name);
    if let Some(chain) = chain_operations {
        let ops: Vec<Value> = chain
            .iter()
            .map(|op| {
                let mut entry = Object::new();
                entry.insert("tool", Value::from(op.tool.as_str()));
                entry.insert("input", Value::Object(op.input.clone()));
                Value::Object(entry)
            })
            .collect();
        let subject = [text("chain `"), tool.clone(), text("`")].concat();
        return describe_operations(&subject, &tool, &ops);
    }
    // Reading a field of `null` throws, at the first one the tool's prompt reads.
    if let Value::Null | Value::Undefined = input {
        let key = match tool_name {
            "file_rename" => "old_path",
            "shell_exec" => "command",
            "git_commit" => "message",
            "git_push" => "remote",
            "batch_execute" => "operations",
            _ => "path",
        };
        let kind = if let Value::Null = input {
            "null"
        } else {
            "undefined"
        };
        let mut error = AppError::new(format!(
            "Cannot read properties of {kind} (reading '{key}')"
        ));
        error.name = "TypeError".to_owned();
        return Err(error);
    }
    let of = |key: &str| shown(input.get(key));
    Ok(match tool_name {
        "file_delete" => {
            let path = of("path")?;
            (
                joined(&[&text("Confirm delete: `"), &path, &text("`?")]),
                [text("Permanently deleting "), path].concat(),
            )
        }
        "file_rename" => {
            let (old, new) = (of("old_path")?, of("new_path")?);
            (
                joined(&[
                    &text("Confirm rename: `"),
                    &old,
                    &text("` → `"),
                    &new,
                    &text("`?"),
                ]),
                [text("Moving "), old, text(" to "), new].concat(),
            )
        }
        "file_delete_directory" => {
            let path = of("path")?;
            (
                joined(&[&text("Confirm DELETE directory: `"), &path, &text("`?")]),
                [
                    text("Recursively deleting "),
                    path,
                    text(" and ALL contents"),
                ]
                .concat(),
            )
        }
        "shell_exec" => {
            let command = of("command")?;
            (
                joined(&[
                    &text("Confirm shell command: `"),
                    head(&command, 100),
                    &text("`?"),
                ]),
                [text("Running: "), command].concat(),
            )
        }
        "git_commit" => {
            let message = of("message")?;
            (
                joined(&[
                    &text("Confirm git commit: \""),
                    head(&message, 80),
                    &text("\"?"),
                ]),
                text("Creating git commit"),
            )
        }
        "git_push" => {
            // Name what is being pushed where.
            let remote = shown_or(input.get("remote"), "origin")?;
            let branch = if truthy(input.get("branch")) {
                [text("branch `"), of("branch")?, text("`")].concat()
            } else {
                text("the current branch")
            };
            let upstream = if truthy(input.get("set_upstream")) {
                text(" and set it as upstream")
            } else {
                Vec::new()
            };
            (
                joined(&[
                    &text("Confirm git push of "),
                    &branch,
                    &text(" to remote `"),
                    &remote,
                    &text("`?"),
                ]),
                [text("Pushing "), branch, text(" to "), remote, upstream].concat(),
            )
        }
        "batch_execute" => {
            let ops = input
                .get("operations")
                .and_then(Value::as_array)
                .unwrap_or_default();
            describe_operations(&text("batch"), &text("batch_execute"), ops)?
        }
        _ => match input.get("path").and_then(Value::as_str) {
            None => (
                joined(&[&text("Confirm `"), &tool, &text("`?")]),
                [text("Running "), tool].concat(),
            ),
            Some(path) => {
                let verb = if tool_name == "file_write" {
                    "create/overwrite"
                } else {
                    "edit"
                };
                let details = if tool_name == "file_edit" {
                    "Replacing text in "
                } else {
                    "Writing to "
                };
                (
                    joined(&[
                        &text(&format!("Confirm file {verb}: `")),
                        path.units(),
                        &text("`?"),
                    ]),
                    [&text(details)[..], path.units()].concat(),
                )
            }
        },
    })
}

/// What a question waits on, past the call itself.
#[derive(Default)]
pub struct ConfirmationWait {
    pub signal: Option<AbortSignal>,
    pub why: Option<String>,
}

/// Asks the sender to confirm a write. `chain_operations` are the steps of a synthesized chain,
/// when `tool_name` is one: a chain has no path of its own.
///
/// # Errors
///
/// The `RangeError` of an input nested too deep to show.
pub async fn request_write_confirmation(
    channel: Rc<dyn Channel>,
    chat_id: &str,
    user_id: Option<&str>,
    tool_name: &str,
    input: &Value,
    chain_operations: Option<&[BatchOperation]>,
    wait: ConfirmationWait,
) -> Result<WriteConfirmationOutcome, AppError> {
    if channel.interactive().is_none() {
        return Ok(WriteConfirmationOutcome::Unavailable);
    }

    let (question, mut details) = prompt_of(tool_name, input, chain_operations)?;
    if let Some(why) = wait.why.filter(|w| !w.is_empty()) {
        details.extend(text(&format!("\nWhy this is asked: {why}.")));
    }

    let request = ConfirmationRequest {
        chat_id: chat_id.to_owned(),
        user_id: user_id.map(str::to_owned),
        question,
        options: vec![JsString::from("Yes"), JsString::from("No")],
        details: Some(JsString::from_units(details).into()),
    };
    let response = answer_or_none(
        move || async move {
            match channel.interactive() {
                Some(interactive) => interactive.request_confirmation(request).await,
                None => Err(AppError::new(
                    "channel.requestConfirmation is not a function",
                )),
            }
        },
        wait.signal,
    )
    .await;

    if YES
        .clone()
        .try_test(trim_units(response.units()))
        .map_err(|e| AppError::new(e.message))?
    {
        return Ok(WriteConfirmationOutcome::Approved);
    }
    // A confirmation that timed out is not a human saying no.
    Ok(
        if response
            .units()
            .iter()
            .copied()
            .eq(CONFIRMATION_NOT_ANSWERED.encode_utf16())
        {
            WriteConfirmationOutcome::Unavailable
        } else {
            WriteConfirmationOutcome::Denied
        },
    )
}
