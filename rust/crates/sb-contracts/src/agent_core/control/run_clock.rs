//! `RunClockView` of `agent-core/control/run-clock.ts`.

pub trait RunClockView {
    fn now(&self) -> f64;
    fn remaining_task_ms(&self) -> f64;
}
