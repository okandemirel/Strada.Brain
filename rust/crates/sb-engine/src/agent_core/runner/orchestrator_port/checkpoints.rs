//! The budget-stop and per-epoch checkpoints.

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetCheckpointParams {
    pub task_id: String,
    pub chat_id: String,
    pub user_id: Option<String>,
    /// Where the owner was talking: a resume replays the request there.
    pub channel_type: Option<String>,
    pub conversation_id: Option<String>,
    pub last_user_message: JsString,
    /// Output tokens the run had spent at the stop.
    pub used: f64,
    /// The output-token cap (infinity when the run stopped on cost).
    pub budget: f64,
    pub touched_files: Vec<String>,
}

/// The rolling checkpoint of the background continue path.
#[derive(Clone, Debug, PartialEq)]
pub struct EpochCheckpointParams {
    pub task_id: String,
    pub chat_id: String,
    pub user_id: Option<String>,
    pub channel_type: Option<String>,
    pub conversation_id: Option<String>,
    pub last_user_message: JsString,
    pub epoch: f64,
    pub touched_files: Vec<JsString>,
}

pub trait CheckpointPort {
    fn save_budget_exceeded_checkpoint(
        &self,
        params: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>>;

    /// A port without a checkpoint store leaves this as it is.
    fn save_rolling_checkpoint(
        &self,
        _params: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}
