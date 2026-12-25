//! The write-back of a lease into its source: what is decided, what is written, what is deleted.

pub(super) mod decide;
mod deletions;
pub(super) mod write;
