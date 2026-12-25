//! What the chain reads in a failure, and what it records of it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::{JsError, JsString};
use sb_log::{Meta, get_logger, sanitize_secrets};
use sb_rt::{AbortReason, AbortSignal, Task};

use super::Inner;
use crate::agents::providers::selection::chain_model_failure::record_classified_failure;
use crate::re::{fixed, test};

fixed!(ABORT, "abort", "i");
fixed!(CANCEL, "cancel", "i");
fixed!(TASK_INTERRUPTED, r"task\.interrupted", "i");

thread_local! {
    /// Seat and model pairs already warned about; per process.
    static WARNED_MODEL_MISMATCHES: RefCell<HashSet<String>> = RefCell::default();
}

pub(super) fn threw(e: JsError) -> AppError {
    AppError {
        name: format!("{:?}", e.kind),
        ..AppError::new(e.message)
    }
}

/// `sanitizeSecrets(message)`.
pub(super) fn sanitized(message: &str) -> Result<JsString, AppError> {
    sanitize_secrets(message).map_err(threw)
}

/// The provider's CDN or proxy may abort a long reasoning request before the model responds.
/// A deliberate cancellation is not that.
pub(super) fn is_reasoning_timeout(
    message: &str,
    provider: &Rc<dyn IAIProvider>,
) -> Result<bool, AppError> {
    let is = |re| test(re, message).map_err(threw);
    Ok(is(&ABORT)?
        && provider.capabilities().thinking_supported == Some(true)
        && !is(&CANCEL)?
        && !is(&TASK_INTERRUPTED)?)
}

/// What an aborted signal was aborted with, as an error.
pub(super) fn abort_reason_of(signal: &AbortSignal) -> AppError {
    let (name, message) = match signal.reason() {
        Some(AbortReason::TimedOut) => ("TimeoutError", "The operation was aborted due to timeout"),
        _ => ("AbortError", "This operation was aborted"),
    };
    AppError {
        name: name.to_owned(),
        ..AppError::new(message)
    }
}

/// Rejects when the signal aborts; never resolves otherwise.
pub(super) fn aborted_promise(signal: &AbortSignal) -> Task<Result<(), AppError>> {
    let task = Task::pending();
    if signal.aborted() {
        task.settle(Err(AppError::new("aborted")));
        return task;
    }
    let rejected = task.clone();
    signal.add_listener(move |_| {
        rejected.settle(Err(AppError::new("aborted")));
        Ok(())
    });
    task
}

impl Inner {
    /// One member per seat, in the order the seats first appear, each the last listed.
    pub(super) fn distinct_seats(&self) -> Vec<Rc<dyn IAIProvider>> {
        distinct(&self.providers)
    }

    pub(super) fn seat_count(&self) -> usize {
        self.distinct_seats().len()
    }

    pub(super) fn names(&self) -> Vec<String> {
        self.providers.iter().map(|p| p.name()).collect()
    }

    pub(super) fn record_seat_failure(
        &self,
        provider: &Rc<dyn IAIProvider>,
        error: &AppError,
        message: &str,
    ) -> Result<(), AppError> {
        record_classified_failure(
            &self.health,
            &provider.name(),
            error,
            message,
            self.seat_count() == 1,
            || self.warn_model_mismatch_once(provider, message),
        )
    }

    /// Recording nothing for a model mismatch would leave no trace of it: one warning per
    /// seat and model says so without walking the seat down.
    fn warn_model_mismatch_once(
        &self,
        provider: &Rc<dyn IAIProvider>,
        message: &str,
    ) -> Result<(), AppError> {
        let at = self
            .providers
            .iter()
            .position(|p| std::ptr::addr_eq(Rc::as_ptr(p), Rc::as_ptr(provider)));
        let model = at
            .and_then(|i| self.attempt_meta.get(i))
            .map(|m| m.model.as_str());
        let name = provider.name();
        let key = format!("{name}\u{0}{}", model.unwrap_or_default());
        if !WARNED_MODEL_MISMATCHES.with_borrow_mut(|warned| warned.insert(key)) {
            return Ok(());
        }
        let mut meta = Meta::new();
        meta.insert("provider", name);
        if let Some(model) = model {
            meta.insert("model", model);
        }
        meta.insert("error", sanitized(message)?.slice(0, Some(300)));
        meta.insert(
            "hint",
            "Every call to this seat with this model fails over. Pick a model the gateway serves.",
        );
        get_logger()
            .map_err(|e| AppError::new(e.to_string()))?
            .warn(
                "Provider rejected the model, not the key; its health is left as it was",
                Some(meta),
            )
            .map_err(threw)
    }
}

pub(super) fn distinct(members: &[Rc<dyn IAIProvider>]) -> Vec<Rc<dyn IAIProvider>> {
    let mut seats: Vec<(String, Rc<dyn IAIProvider>)> = Vec::new();
    for member in members {
        let name = member.name();
        match seats.iter_mut().find(|(have, _)| *have == name) {
            Some(seat) => seat.1 = member.clone(),
            None => seats.push((name, member.clone())),
        }
    }
    seats.into_iter().map(|(_, member)| member).collect()
}
