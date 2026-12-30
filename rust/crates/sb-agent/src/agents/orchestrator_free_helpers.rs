//! `agents/orchestrator-free-helpers.ts`.

use sb_js::{JsString, json};
use sb_net::net::{ErrorInfo, Thrown};
use sb_rt::{AbortSignal, Task};

/// The error `rejectWhenAborted` rejects with when `signal` aborts; it never resolves, so the
/// task settles only as the rejection.
///
/// An `Error` reason is that reason. Anything else is wrapped, with the reason as its cause.
pub fn reject_when_aborted(signal: &AbortSignal) -> Task<Thrown> {
    let task: Task<Thrown> = Task::pending();
    if let Some(reason) = signal.reason() {
        task.settle(failure(Thrown::from_reason(&reason)));
        return task;
    }
    let settled = task.clone();
    signal.add_listener(move |reason| {
        settled.settle(failure(Thrown::from_reason(reason)));
        Ok(())
    });
    task
}

fn failure(reason: Thrown) -> Thrown {
    if reason.is_error() {
        return reason;
    }
    let shown = match &reason {
        Thrown::Value(value) => JsString::from(json::stringify(value).unwrap_or_default().as_str()),
        _ => JsString::from("\"no reason\""),
    };
    let mut message = JsString::from("Call aborted: ");
    message.push(&shown);
    Thrown::from(ErrorInfo {
        name: "Error".to_owned(),
        message,
        cause: Some(reason),
        ..ErrorInfo::default()
    })
}
