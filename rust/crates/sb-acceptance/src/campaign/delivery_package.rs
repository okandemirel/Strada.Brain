//! `campaign/delivery-package.ts`: the persistent delivery package. It measures nothing of its
//! own: every field is copied from a store that owns it, and every field nobody measured is a row
//! that says so. `present`, `failed`, `missing` and `not-measured` are four different answers, and
//! a piece is never omitted.

mod assemble;
mod gather;
mod model;
mod pieces;
mod render;
mod store;
mod verdicts;

pub use super::artifact_run_command::artifact_run_command;
pub use assemble::assemble_delivery_package;
pub use gather::{
    DeliveryFactSources, DeliverySpendReading, SelectedFrame, gather_delivery_package_facts,
    gather_diff_facts,
};
pub use model::{
    DELIVERY_PIECE_ORDER, DeliveryArtifactFacts, DeliveryCampaignFacts, DeliveryCommit,
    DeliveryDiffAttribution, DeliveryDiffFacts, DeliveryError, DeliveryHowToRunFacts,
    DeliveryPackage, DeliveryPackageFacts, DeliveryPieceId, DeliveryPieceState,
    DeliveryRecordingFacts, DeliverySpendFacts, MAX_DELIVERY_ITEMS, MAX_DELIVERY_RECEIPTS,
    MAX_FALSE_GREENS,
};
pub use render::render_delivery_package;
pub use store::{
    DeliveryCompleteness, DeliveryPackageStore, DeliveryPackageSummary, DeliveryPackageView,
    StoredDeliveryPackage,
};
pub use verdicts::{DeliveryFalseGreen, collect_false_greens};
