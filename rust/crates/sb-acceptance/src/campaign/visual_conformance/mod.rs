//! `campaign/visual-conformance.ts`: does the delivered game look like the GDD says it should?

mod acceptance;
mod frame_select;
mod judge;
mod look_description;

pub use acceptance::*;
pub use frame_select::*;
pub use judge::*;
pub use look_description::*;
