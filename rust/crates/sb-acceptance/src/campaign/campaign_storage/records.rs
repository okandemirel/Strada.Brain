//! What the storage hands out and takes.

use std::ops::{Deref, DerefMut};

use sb_js::JsString;
use sb_js::json::Value;

use crate::campaign::model::Campaign;
use crate::campaign::scope_types::{AcceptanceSource, GreenInput, Judgement};

/// What a stored row holds in the columns the original hands through unchecked. A save
/// writes it back where the campaign has not changed what it says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredRaw {
    pub milestones: Option<Value>,
    pub requirements: Option<Value>,
    /// Number columns that hold text, which only a hand edit writes.
    pub columns: Vec<(&'static str, Value)>,
}

/// A campaign with the stored JSON it was read from. A campaign built in code has none.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredCampaign {
    pub campaign: Campaign,
    pub raw: StoredRaw,
}

impl From<Campaign> for StoredCampaign {
    fn from(campaign: Campaign) -> Self {
        Self {
            campaign,
            raw: StoredRaw::default(),
        }
    }
}

impl Deref for StoredCampaign {
    type Target = Campaign;

    fn deref(&self) -> &Campaign {
        &self.campaign
    }
}

impl DerefMut for StoredCampaign {
    fn deref_mut(&mut self) -> &mut Campaign {
        &mut self.campaign
    }
}

/// An acceptance file as stored: its canonical bytes and when the system last wrote them.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredAcceptance {
    pub file: AcceptanceSource,
    pub written_at_ms: f64,
}

/// One verdict to append, with the input the judge read.
#[derive(Clone, Debug, PartialEq)]
pub struct JudgementEntry {
    pub campaign_id: String,
    pub attempt_key: String,
    pub at_ms: f64,
    pub input: GreenInput,
    pub judgement: Judgement,
    pub unjudged: InputExtras,
}

/// What the original's input holds that the judge does not read and `GreenInput` has no place
/// for. It is stored, and the input's hash covers it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputExtras {
    /// `writtenAtMs` of each of `input.sources`, in their order.
    pub source_written_at_ms: Vec<f64>,
    /// How many nodes the run had, and how many of them no verifier reviewed.
    pub nodes: Option<f64>,
    pub unverified_nodes: Option<f64>,
}

/// A stored verdict. The columns are read back unchecked, so the judgement and the input are the
/// JSON as stored; `codec` reads them.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredJudgement {
    pub campaign_id: String,
    pub milestone_id: String,
    pub attempt_key: String,
    pub at_ms: f64,
    pub mode: String,
    pub revision: String,
    /// `{green, basis, caveats}` or `{green, state, reasons}`.
    pub judgement: Value,
    /// The judge's input exactly as appended; absent when `unreadable`.
    pub input: Option<Value>,
    pub input_sha256: String,
    /// Why this verdict cannot be replayed.
    pub unreadable: Option<JsString>,
}
