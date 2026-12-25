//! `channels/streaming-buffer.ts`: text updates flushed at most once per throttle window.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{TimerHandle, date_now, set_timeout, start};

pub type Flush = Rc<dyn Fn(JsString) -> LocalFuture<'static, Result<(), AppError>>>;

pub struct StreamingBufferOptions {
    /// Minimum milliseconds between flushes.
    pub throttle_ms: f64,
    pub on_flush: Flush,
    /// Called instead of `on_flush` for the final text.
    pub on_finalize: Option<Flush>,
    /// Whether a pending deferred flush does not keep the process alive.
    pub unref: bool,
}

#[derive(Default)]
struct State {
    accumulated_text: JsString,
    last_update: f64,
    update_queued: bool,
    throttle_timer: Option<TimerHandle>,
    finalized: bool,
}

impl State {
    fn clear_timer(&mut self) {
        if let Some(timer) = self.throttle_timer.take() {
            timer.clear();
        }
        self.update_queued = false;
    }
}

#[derive(Clone)]
pub struct StreamingBuffer {
    opts: Rc<StreamingBufferOptions>,
    state: Rc<RefCell<State>>,
}

impl StreamingBuffer {
    pub fn new(opts: StreamingBufferOptions) -> Self {
        Self {
            opts: Rc::new(opts),
            state: Rc::default(),
        }
    }

    /// Accumulates new text and flushes if outside the throttle window.
    pub fn update(&self, text: JsString) -> impl Future<Output = Result<(), AppError>> + use<> {
        let this = self.clone();
        async move {
            let flush_now = {
                let mut state = this.state.borrow_mut();
                if state.finalized {
                    return Ok(());
                }
                state.accumulated_text = text;
                let elapsed = date_now() - state.last_update;
                if elapsed < this.opts.throttle_ms {
                    if !state.update_queued {
                        state.update_queued = true;
                        let timer = this.deferred(this.opts.throttle_ms - elapsed);
                        if this.opts.unref {
                            timer.unref();
                        }
                        state.throttle_timer = Some(timer);
                    }
                    return Ok(());
                }
                state.accumulated_text.clone()
            };
            start((this.opts.on_flush)(flush_now)).await?;
            this.state.borrow_mut().last_update = date_now();
            Ok(())
        }
    }

    /// The deferred flush inside a throttle window.
    fn deferred(&self, ms: f64) -> TimerHandle {
        let this = self.clone();
        set_timeout(ms, move || {
            let text = {
                let mut state = this.state.borrow_mut();
                state.update_queued = false;
                state.throttle_timer = None;
                if state.finalized {
                    return;
                }
                state.accumulated_text.clone()
            };
            // Best effort: nobody hears of a failure.
            let _ = start((this.opts.on_flush)(text));
            this.state.borrow_mut().last_update = date_now();
        })
    }

    /// Cancels a pending flush and writes the definitive text; later updates do nothing.
    pub fn finalize(&self, text: JsString) -> impl Future<Output = Result<(), AppError>> + use<> {
        let this = self.clone();
        async move {
            {
                let mut state = this.state.borrow_mut();
                if state.finalized {
                    return Ok(());
                }
                state.finalized = true;
                state.clear_timer();
                state.accumulated_text = text.clone();
            }
            let flush = this
                .opts
                .on_finalize
                .as_ref()
                .unwrap_or(&this.opts.on_flush);
            start(flush(text)).await
        }
    }

    /// Marks the buffer finalized without flushing.
    pub fn clear_on_disconnect(&self) {
        let mut state = self.state.borrow_mut();
        state.finalized = true;
        state.clear_timer();
    }
}
