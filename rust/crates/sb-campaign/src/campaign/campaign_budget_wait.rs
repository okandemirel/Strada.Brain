//! `campaign/campaign-budget-wait.ts`: a run the wallet stopped is waiting, not failed. The
//! executor parks it with `BUDGET_WAIT_MARKER`, re-checks every hour and resumes it when the
//! window drains; the campaign holds its sprint (or draft) for that instead of judging it, and
//! the wait is not counted against the sprint's time box.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use sb_acceptance::campaign::types::{BudgetWait, CampaignMilestone};
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_tasks::tasks::budget_wait::BUDGET_WAIT_MARKER;

/// The executor re-checks hourly and writes the parked row each time. A row untouched for longer
/// than this has lost that appointment (a restart), so the campaign submits the work again itself.
pub const BUDGET_RECHECK_HORIZON_MS: f64 = 75.0 * 60_000.0;

/// The part of the task manager a budget wait reads.
pub trait BudgetTasks {
    fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, AppError>;
}

type Pending = Vec<(String, f64)>;

thread_local! {
    /// The one pending re-check per parked task: every hourly re-park settles again.
    static ARMED: RefCell<Vec<(Weak<dyn BudgetTasks>, Pending)>> = const { RefCell::new(Vec::new()) };
}

pub struct BudgetHold<'a> {
    pub tasks: Rc<dyn BudgetTasks>,
    pub task_id: Option<&'a str>,
    /// The sprint whose time box must not run while it waits; absent for the GDD draft.
    pub milestone: Option<&'a mut CampaignMilestone>,
    pub status: TaskStatus,
    pub output: &'a JsString,
    /// Look at the lineage again after `wait_ms`.
    pub recheck: &'a mut dyn FnMut(f64),
    /// Submit the work again, charging nothing.
    pub resubmit: &'a mut dyn FnMut(&Task),
}

/// True when the settle was a budget wait, and it has been dealt with.
///
/// # Errors
/// What the task store says when the lineage cannot be read.
pub fn hold_for_budget(hold: BudgetHold<'_>, now: f64) -> Result<bool, AppError> {
    if hold.status != TaskStatus::Blocked && hold.status != TaskStatus::Failed {
        return Ok(false);
    }
    if crate::units::index_of(
        hold.output.units(),
        &crate::units::units(BUDGET_WAIT_MARKER),
        0,
    )
    .is_none()
    {
        return Ok(false);
    }
    let Some(task_id) = hold.task_id else {
        return Ok(false);
    };
    let Some(parked) = hold.tasks.find_latest_lineage_task(task_id)? else {
        return Ok(false);
    };
    let stale_at = parked.updated_at + BUDGET_RECHECK_HORIZON_MS;
    if let Some(milestone) = hold.milestone {
        count_wait(milestone, &parked.id, now);
    }
    if now >= stale_at {
        (hold.resubmit)(&parked);
        return Ok(true);
    }
    if let Some(wait_ms) = arm(&hold.tasks, &parked.id, stale_at, now) {
        (hold.recheck)(wait_ms);
    }
    Ok(true)
}

/// The wait of the re-check to arm, or `None` when one is still pending.
fn arm(tasks: &Rc<dyn BudgetTasks>, id: &str, stale_at: f64, now: f64) -> Option<f64> {
    ARMED.with_borrow_mut(|armed| {
        armed.retain(|(owner, _)| owner.strong_count() > 0);
        let at = armed
            .iter()
            .position(|(owner, _)| std::ptr::addr_eq(owner.as_ptr(), Rc::as_ptr(tasks)))
            .unwrap_or_else(|| {
                armed.push((Rc::downgrade(tasks), Vec::new()));
                armed.len() - 1
            });
        let (_, pending) = armed.get_mut(at)?;
        let until = pending.iter_mut().find(|(known, _)| known == id);
        // A re-check armed for no number stays pending.
        let due = until.as_ref().map_or(0.0, |(_, until)| *until) <= now;
        if !due {
            return None;
        }
        let wait_ms = stale_at - now + 60_000.0;
        match until {
            Some((_, until)) => *until = now + wait_ms,
            None => pending.push((id.to_owned(), now + wait_ms)),
        }
        Some(wait_ms)
    })
}

/// Adds the time since this same parked task was last seen waiting.
fn count_wait(milestone: &mut CampaignMilestone, task_id: &str, now: f64) {
    let Some(clock) = milestone.evidence.started_at_ms else {
        return;
    };
    let last = milestone
        .budgets
        .budget_wait
        .as_ref()
        .filter(|w| w.clock == clock);
    let since = match last {
        Some(last) if last.task_id == task_id => now - last.seen_at,
        _ => 0.0,
    };
    milestone.budgets.budget_wait = Some(BudgetWait {
        clock,
        task_id: task_id.to_owned(),
        seen_at: now,
        waited_ms: last.map_or(0.0, |w| w.waited_ms) + since,
    });
}

/// How long the sprint has been worked on: its time-box clock, less the budget waits on it.
#[must_use]
pub fn worked_ms(milestone: &CampaignMilestone, now: f64) -> f64 {
    // `!clock`: absent, 0 or NaN.
    let Some(clock) = milestone
        .evidence
        .started_at_ms
        .filter(|c| *c != 0.0 && !c.is_nan())
    else {
        return 0.0;
    };
    let waited = milestone
        .budgets
        .budget_wait
        .as_ref()
        .filter(|w| w.clock == clock)
        .map_or(0.0, |w| w.waited_ms);
    now - clock - waited
}
