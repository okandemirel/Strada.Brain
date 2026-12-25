//! `channels/streaming-buffer.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{advance, run_virtual};
use sb_channels::channels::streaming_buffer::{Flush, StreamingBuffer, StreamingBufferOptions};
use sb_js::JsString;

type Calls = Rc<RefCell<Vec<String>>>;

/// A mock that keeps the texts it was called with.
fn mock() -> (Calls, Flush) {
    let calls = Calls::default();
    let kept = calls.clone();
    let flush: Flush = Rc::new(move |text: JsString| {
        kept.borrow_mut().push(text.to_string_lossy());
        Box::pin(async { Ok(()) })
    });
    (calls, flush)
}

fn buffer(on_flush: Flush, on_finalize: Option<Flush>) -> StreamingBuffer {
    StreamingBuffer::new(StreamingBufferOptions {
        throttle_ms: 1000.0,
        on_flush,
        on_finalize,
        unref: false,
    })
}

async fn run_all_timers() {
    advance(60_000.0).await;
}

fn text(value: &str) -> JsString {
    JsString::from(value)
}

#[test]
fn flushes_immediately_when_outside_throttle_window() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let buf = buffer(on_flush, None);
        buf.update(text("hello")).await.unwrap();
        assert_eq!(*flushed.borrow(), ["hello"]);
    });
}

#[test]
fn defers_second_update_when_inside_throttle_window_flush_happens_once() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let buf = buffer(on_flush, None);
        buf.update(text("first")).await.unwrap();
        assert_eq!(flushed.borrow().len(), 1);
        buf.update(text("second")).await.unwrap();
        assert_eq!(flushed.borrow().len(), 1);
        run_all_timers().await;
        assert_eq!(*flushed.borrow(), ["first", "second"]);
    });
}

#[test]
fn calls_on_finalize_with_final_text_and_cancels_pending_deferred_flush() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let (finalized, on_finalize) = mock();
        let buf = buffer(on_flush, Some(on_finalize));
        buf.update(text("partial")).await.unwrap();
        buf.update(text("partial2")).await.unwrap();
        buf.finalize(text("FINAL")).await.unwrap();
        assert_eq!(*finalized.borrow(), ["FINAL"]);
        run_all_timers().await;
        assert_eq!(flushed.borrow().len(), 1);
    });
}

#[test]
fn falls_back_to_on_flush_when_no_on_finalize_provided() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let buf = buffer(on_flush, None);
        buf.finalize(text("FINAL")).await.unwrap();
        assert!(flushed.borrow().contains(&"FINAL".to_owned()));
    });
}

#[test]
fn subsequent_update_calls_after_finalize_are_no_ops() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let buf = buffer(on_flush, None);
        buf.finalize(text("FINAL")).await.unwrap();
        flushed.borrow_mut().clear();
        buf.update(text("post-finalize")).await.unwrap();
        run_all_timers().await;
        assert!(flushed.borrow().is_empty());
    });
}

#[test]
fn double_finalize_is_a_no_op_for_the_second_call() {
    run_virtual(async {
        let (_flushed, on_flush) = mock();
        let (finalized, on_finalize) = mock();
        let buf = buffer(on_flush, Some(on_finalize));
        buf.finalize(text("FINAL")).await.unwrap();
        buf.finalize(text("IGNORED")).await.unwrap();
        assert_eq!(finalized.borrow().len(), 1);
    });
}

#[test]
fn cancels_pending_deferred_flush_so_no_timer_fires_after_disconnect() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let buf = buffer(on_flush, None);
        buf.update(text("first")).await.unwrap();
        buf.update(text("second")).await.unwrap();
        flushed.borrow_mut().clear();
        buf.clear_on_disconnect();
        run_all_timers().await;
        assert!(flushed.borrow().is_empty());
    });
}

#[test]
fn makes_subsequent_updates_no_ops() {
    run_virtual(async {
        let (flushed, on_flush) = mock();
        let buf = buffer(on_flush, None);
        buf.clear_on_disconnect();
        buf.update(text("after disconnect")).await.unwrap();
        assert!(flushed.borrow().is_empty());
    });
}
