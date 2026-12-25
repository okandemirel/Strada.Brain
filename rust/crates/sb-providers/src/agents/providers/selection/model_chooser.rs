//! `agents/providers/selection/model-chooser.ts`: the types only. The chooser itself is ported
//! by its own unit.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;

use crate::agents::providers::provider_behavioral_profiles::WorkloadType;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatModel {
    pub seat: String,
    pub model: String,
}

/// `Worker` is judged on the kind of work, `Unmeasured` (a reviewer) on the whole record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChoiceRole {
    #[default]
    Worker,
    Unmeasured,
}

/// The delegation tier asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Local,
    Cheap,
    Standard,
    Premium,
}

pub type Allows = Rc<dyn Fn(&SeatModel) -> bool>;

#[derive(Clone)]
pub struct ChoiceRequest {
    pub kind: WorkloadType,
    pub role: ChoiceRole,
    /// What today's code would run.
    pub baseline: SeatModel,
    /// `seatModelKey` of the models that already failed this conversation.
    pub failed: Option<HashSet<String>>,
    /// What the asking place may not take.
    pub allows: Option<Allows>,
    pub tier: Option<Tier>,
    /// The work needs to see images.
    pub vision: Option<bool>,
}

/// The label, the verdict count and the blended price of one model on one kind of work.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub label: String,
    pub n: f64,
    /// `None`: "unknown".
    pub price: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelPick {
    pub seat: String,
    pub model: String,
    /// Neither configured nor chosen by the owner.
    pub newcomer: bool,
    /// The seat's own list holds it, so a subscription may send it.
    pub account_listed_model: bool,
    pub why: String,
    pub label: Option<String>,
    pub n: Option<f64>,
    pub price: Option<f64>,
}

/// What the selector asks of the chooser.
pub trait ModelChooser {
    /// The replacement for the baseline; `None` when today's choice stands.
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError>;
    /// The newcomer whose turn it is to be tried on this kind of work.
    fn trial(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError>;
    fn standing(
        &self,
        kind: WorkloadType,
        role: ChoiceRole,
        model: &SeatModel,
    ) -> Result<Standing, AppError>;
    fn stands(&self, pick: Option<&ModelPick>, baseline: &SeatModel) -> Result<bool, AppError>;
}
