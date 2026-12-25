//! Reading C# as far as these checks need it.

pub(super) mod lexer;
mod names;

pub(super) use names::{INHERITED_CALLS, unrooted_in};
pub use names::{UnrootedNamesOptions, check_body_sha, system_asserts_row, unrooted_names};
