//! The campaign's types as the JSON the original writes, and back.

use sb_js::json::Value;

use crate::campaign::model::CampaignMilestone;
use crate::campaign::scope_types::{
    AcceptanceTestRef, AcceptanceWriter, GreenInput, Judgement, RequirementLedger,
};

pub fn decode_milestone(_value: &Value) -> CampaignMilestone {
    unimplemented!()
}

pub fn encode_milestone(_milestone: &CampaignMilestone) -> Value {
    unimplemented!()
}

pub fn decode_ledger(_value: &Value) -> RequirementLedger {
    unimplemented!()
}

pub fn encode_ledger(_ledger: &RequirementLedger) -> Value {
    unimplemented!()
}

pub fn decode_green_input(_value: &Value) -> GreenInput {
    unimplemented!()
}

pub fn encode_green_input(_input: &GreenInput) -> Value {
    unimplemented!()
}

/// `{green: true, basis, caveats}` or `{green: false, state, reasons}`.
pub fn encode_judgement(_judgement: &Judgement) -> Value {
    unimplemented!()
}

pub fn decode_writer(_value: &Value) -> AcceptanceWriter {
    unimplemented!()
}

pub fn encode_writer(_writer: &AcceptanceWriter) -> Value {
    unimplemented!()
}

pub fn decode_test_ref(_value: &Value) -> AcceptanceTestRef {
    unimplemented!()
}

pub fn encode_test_ref(_test: &AcceptanceTestRef) -> Value {
    unimplemented!()
}

/// `raw` as a save writes it back once the campaign says `mine` where reading `raw` gave
/// `base`: unchanged parts keep the stored bytes, keys nothing reads stay.
pub fn merge(_raw: &Value, _base: &Value, _mine: &Value) -> Value {
    unimplemented!()
}
