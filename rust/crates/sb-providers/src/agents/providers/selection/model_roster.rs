//! `agents/providers/selection/model-roster.ts`: what this unit asks of the roster. The roster
//! itself is ported by its own unit.

use sb_contracts::AppError;

pub trait ModelRoster {
    fn benched_until(&self, seat: &str, model: &str, now: f64) -> Result<Option<f64>, AppError>;
    fn bench(
        &self,
        seat: &str,
        model: &str,
        ms: f64,
        reason: &str,
        now: f64,
    ) -> Result<f64, AppError>;
    fn strike(
        &self,
        seat: &str,
        model: &str,
        reason: &str,
        now: f64,
    ) -> Result<Option<f64>, AppError>;
    fn clear_strikes(&self, seat: &str, model: &str) -> Result<(), AppError>;
}
