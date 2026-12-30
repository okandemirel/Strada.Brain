//! `tasks/task-manager.ts`: business logic and state machine for task lifecycle: creation,
//! status transitions, cancellation and startup recovery.

mod continuation;
mod events;
mod lifecycle;
mod queries;
mod recovery;
mod replay_prompt;
mod submission;
mod traits;

pub use events::{TaskEvent, TaskEventListener};
pub use lifecycle::TaskManager;
pub use replay_prompt::is_replay_prompt;
pub use submission::SubmitOptions;
