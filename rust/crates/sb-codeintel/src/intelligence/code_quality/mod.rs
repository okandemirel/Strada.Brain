//! `intelligence/code-quality.ts`: anti-patterns, quality scores and suggestions for C# and
//! Strada.Core projects.

mod analyze;
mod report;
mod rules;

pub use analyze::{analyze_file, analyze_project};
pub use report::*;
