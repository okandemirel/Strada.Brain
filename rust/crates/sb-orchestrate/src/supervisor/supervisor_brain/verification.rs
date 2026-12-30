//! The deadline of one node's verification.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_goals::supervisor::supervisor_types::{Verdict, VerificationVerdict};
use sb_js::JsString;
use sb_js::number::round;
use sb_rt::{AbortSignal, Task, race, set_timeout, start};

use crate::supervisor::text::js;

/// How long one node's verification may take before it is given up on.
pub const VERIFY_TIMEOUT_MS: f64 = 5.0 * 60_000.0;

pub type Verification<N> = Rc<dyn Fn(N) -> Task<Result<VerificationVerdict, AppError>>>;

fn skipped(issue: JsString, by: &str) -> Result<VerificationVerdict, AppError> {
    Ok(VerificationVerdict {
        verdict: Verdict::Skipped,
        issues: Some(vec![issue]),
        verifier_provider: by.to_string(),
        independent: None,
        unanswered: None,
    })
}

/// Bounds a verification call: one nobody answered, in time or before an abort, is "skipped".
/// The call that lost keeps running.
pub fn with_verify_deadline<N: 'static>(
    verify: Verification<N>,
    timeout_ms: f64,
    signal: Option<AbortSignal>,
) -> Verification<N> {
    Rc::new(move |node| {
        let (verify, signal) = (verify.clone(), signal.clone());
        start(async move {
            let call = verify(node);
            let gave_up: Task<Result<VerificationVerdict, AppError>> = Task::pending();
            let expire = gave_up.clone();
            let timer = set_timeout(timeout_ms, move || {
                expire.settle(skipped(
                    js!(
                        "verification did not answer within ",
                        round(timeout_ms / 1000.0),
                        "s"
                    ),
                    "timeout",
                ));
            });
            timer.unref();
            let mut listener = None;
            if let Some(signal) = &signal {
                let abandon = gave_up.clone();
                let on_abort = move || {
                    abandon.settle(skipped(
                        "verification abandoned: the run was aborted".into(),
                        "aborted",
                    ));
                };
                if signal.aborted() {
                    on_abort();
                } else {
                    listener = Some(signal.add_listener(move |_| {
                        on_abort();
                        Ok(())
                    }));
                }
            }
            let verdict = race(vec![call, gave_up]).await.value;
            timer.clear();
            if let (Some(signal), Some(listener)) = (&signal, listener) {
                signal.remove_listener(listener);
            }
            verdict
        })
    })
}
