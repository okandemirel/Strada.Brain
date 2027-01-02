//! What it costs to hand a promise on.

use sb_rt::yield_now;

/// `value`, returned from an async function that the original's async arrow returns: the arrow
/// takes that promise over, which costs two more turns before its caller goes on.
pub(super) async fn taken_over<T>(value: T) -> T {
    yield_now().await;
    yield_now().await;
    value
}
