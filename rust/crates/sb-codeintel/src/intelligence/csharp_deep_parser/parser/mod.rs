mod file;
mod members;
mod skip;
mod type_ref;
mod types;

pub use file::{MAX_FILE_SIZE, parse_deep};

use sb_js::DepthGuard;

use super::lexer::Cursor;

/// The recursions of the parser share Node's one stack: its bytes, and what a level of each takes.
mod stack {
    pub(super) const BYTES: usize = 984 * 1024;
    pub(super) const CLASS: usize = 328;
    pub(super) const STRUCT: usize = 371;
    pub(super) const NAMESPACE: usize = 269;
    pub(super) const REF: usize = 143;
    pub(super) const TUPLE: usize = 161;

    /// `members.push(...nested)`, which puts every element on the stack.
    pub(super) fn spread(elements: usize) -> usize {
        4500 + elements * 8
    }
}

struct Parser {
    tokens: Cursor,
    stack: DepthGuard,
}
