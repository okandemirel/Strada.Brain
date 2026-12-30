//! `src/daemon/heartbeat-loop.test.ts`, case by case. Dates of the original's 2026 are the same
//! calendar days of 2082 (`triggers_b`).

#![allow(clippy::unwrap_used)]

mod common;
mod triggers_b;

#[path = "heartbeat"]
mod heartbeat {
    mod support;

    mod fire_now;
    mod history;
    mod lifecycle;
    mod ticks;
    mod walls;
}
