//! `announceBlockedOnce` of `tasks/block-announcement.ts`: a manager that can holds the block,
//! one that cannot, or none, just runs the function.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::tasks::orchestrator_contract::{ITaskManager, TaskLink, TaskSummary};
use sb_js::JsString;
use sb_js::json::Value;
use sb_tasks::tasks::block_announcement::announce_blocked_once;

#[derive(Default)]
struct Holding(RefCell<Vec<String>>);

impl ITaskManager for Holding {
    fn announce_blocked_once(
        &self,
        id: &str,
        f: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(format!("held {id}"));
        let result = f();
        self.0.borrow_mut().push("released".to_owned());
        result
    }
    fn update_status(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn complete(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn fail(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn block(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn append_task_notice(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn attach_goal_root(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn retry_goal_root(&self, _: &str, _: Option<&str>) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn retry_task(&self, _: &str) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn list_stuck_executing(&self, _: f64) -> Result<Vec<Value>, AppError> {
        Ok(Vec::new())
    }
    fn list_tasks(&self, _: &str, _: f64) -> Result<Vec<TaskSummary>, AppError> {
        Ok(Vec::new())
    }
    fn replan_goal_root(&self, _: &str, _: Option<&[JsString]>) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn get_status(&self, _: &str) -> Result<Option<TaskLink>, AppError> {
        Ok(None)
    }
    fn has_active_foreground_tasks(&self, _: Option<&[String]>) -> Result<bool, AppError> {
        Ok(false)
    }
}

#[test]
fn the_function_runs_inside_the_hold_of_a_manager_and_its_error_comes_out() {
    let manager = Holding::default();
    let result = announce_blocked_once(Some(&manager), "t1", &mut || {
        manager.0.borrow_mut().push("ran".to_owned());
        Err(AppError::new("boom"))
    });
    assert_eq!(result.unwrap_err().message, "boom");
    assert_eq!(*manager.0.borrow(), ["held t1", "ran", "released"]);
}

#[test]
fn without_a_manager_the_function_just_runs() {
    let mut ran = 0;
    announce_blocked_once(None, "t1", &mut || {
        ran += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(ran, 1);
}
