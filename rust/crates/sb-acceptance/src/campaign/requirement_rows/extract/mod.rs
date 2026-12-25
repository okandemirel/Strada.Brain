//! The shapes a row is read from.

pub(super) mod claims;
pub(super) mod labels;
pub(super) mod screens;
pub(super) mod sentences;
pub(super) mod tables;

use crate::campaign::scope_types::{RequirementBounds, RequirementKind};

#[derive(Clone)]
pub(super) struct Candidate {
    pub text: Vec<u16>,
    pub start: usize,
    pub end: usize,
    pub label: Option<Vec<u16>>,
    /// Kind fixed by the shape that found it; otherwise classified.
    pub kind: Option<RequirementKind>,
    pub bounds: Option<RequirementBounds>,
}

impl Candidate {
    pub(super) fn plain(text: Vec<u16>, start: usize, end: usize) -> Candidate {
        Candidate {
            text,
            start,
            end,
            label: None,
            kind: None,
            bounds: None,
        }
    }
}
