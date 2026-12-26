//! Turns a recorded input into the crate's types, calls it, and writes what the original wrote.

mod inputs;
mod ops;

#[allow(unused_imports)] // used by check_w6e only
pub use inputs::facts;
pub use ops::World;
