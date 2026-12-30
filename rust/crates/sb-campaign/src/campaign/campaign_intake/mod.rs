//! `campaign/campaign-intake.ts`: the "GDD shared / game idea written" detection. A two-stage
//! pipeline: scan the message, then decide.

mod aim;
mod clause_index;
mod design_select;
mod document_names;
mod lexicon;
mod request;
mod scanner;

pub use design_select::inline_design_in;
pub use document_names::{
    document_words, is_never_the_design, is_support_document, name_says_design, speaks_of_the_gdd,
};
pub use request::{
    CampaignIntent, Request, also_offered, detect_campaign_intent, turned_away, whole_game_request,
};
pub use scanner::{NamedDocument, prose_of, without_markup};

pub(crate) use lexicon::BUILD_INTENT_RE;
pub(crate) use request::{turned_away_in, whole_game_request_in};
pub(crate) use scanner::{Reading, document_text_of};
