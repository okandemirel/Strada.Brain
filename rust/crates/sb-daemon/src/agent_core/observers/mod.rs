//! `agent-core/observers/`.

pub mod build_state_observer;
pub mod git_state_observer;
pub mod index;
pub mod trigger_observer;
pub mod user_activity_observer;

// W9-03, owner list: written and never wired.
pub mod file_watch_observer;
pub mod test_result_observer;
