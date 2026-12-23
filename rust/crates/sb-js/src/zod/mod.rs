//! What `zod` 4 says about a value, for the shapes the app declares: the issues, their wording
//! and order, `error.message`, `z.prettifyError`, and the value a successful parse gives.
//!
//! A schema is built as it is in the TypeScript, method for method. Functions given to
//! `refine`, `superRefine`, `transform` and `preprocess` stay the caller's.

mod checks;
mod issue;
mod run;
mod schema;

pub use issue::{Issues, PathSegment, Refinement};
pub use schema::{
    Schema, array, boolean, coerce_number, discriminated_union, enumeration, ipv4, ipv6, literal,
    loose_object, number, object, preprocess, record, strict_object, string, transform, union,
    unknown,
};
