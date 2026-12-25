//! `campaign/acceptance-author.ts`: the acceptance test writer.
//!
//! A milestone is green only when its own GDD rows pass checks the system owns. Those checks are
//! only worth something if they test what the GDD says, not what the worker built. So this role
//! is shown exactly three things: each row's verbatim text with its section, line, kind, bounds
//! and unit; the harness's API; and the project's public signatures. Never worker code, worker
//! tests or worker reports. Every prompt is built field by field from those.
//!
//! It is a separate role on a different model: `pick_writer` takes a healthy model that did not
//! work on the milestone, and when none is healthy it writes with a worker's model, records
//! `same-model` and says so.
//!
//! It returns bodies only, and each passes `lint_acceptance_body` first. A reply is strict JSON;
//! what is unreadable, missing or refused by the lint is asked again once, in one batched call,
//! and then reported as a fault. Calls stay inside the plan's caps.

pub use super::acceptance::author::AcceptanceAuthor;
pub use super::acceptance::writer_prompt::{
    MAX_WRITER_CALLS, WRITER_BATCH_ROWS, WRITER_MAX_OUTPUT_TOKENS, acceptance_write_context,
};
pub use super::acceptance::writer_reply::{WriterReply, parse_writer_reply};
pub use super::acceptance::writer_select::{
    AcceptanceAuthorOptions, ConfiguredWriter, PickedWriter, WriterProviderSource,
};
