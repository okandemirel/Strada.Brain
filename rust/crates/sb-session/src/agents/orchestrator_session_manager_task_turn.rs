//! `agents/orchestrator-session-manager-task-turn.ts`: task turns, the user-role turns a person
//! (or the run's request) wrote, kept apart from the user-role turns the loop writes itself.

use std::rc::Rc;

use sb_js::json::{Object, Value};

use super::message::{Message, member, object, role_is};

/// A user turn that sets what the run is for. Every turn a person or a run request writes is
/// made here. The mark is a field, so it stays off the wire and survives a restart.
pub fn task_turn(content: impl Into<Value>) -> Message {
    Rc::new(object([
        ("role", "user".into()),
        ("content", content.into()),
        ("taskTurn", true.into()),
    ]))
}

/// A turn made by [`task_turn`].
pub fn is_task_turn(message: &Object) -> bool {
    role_is(message, "user") && member(message, "taskTurn").as_bool() == Some(true)
}

/// A user-role turn the system writes for the model: a gate or the replan prompt. Every gate and
/// replan prompt goes through here.
pub fn push_system_turn(messages: &mut Vec<Message>, content: impl Into<Value>) {
    messages.push(Rc::new(object([
        ("role", "user".into()),
        ("content", content.into()),
        ("systemTurn", true.into()),
    ])));
}

/// A turn written by [`push_system_turn`].
pub fn is_system_turn(message: &Object) -> bool {
    role_is(message, "user") && member(message, "systemTurn").as_bool() == Some(true)
}

/// Index of the run's task: the newest task turn, `None` when the history holds none.
pub fn last_task_turn_index(messages: &[Message]) -> Option<usize> {
    messages.iter().rposition(|m| is_task_turn(m))
}

/// The history of a fresh per-run session.
pub struct FreshRunSession {
    pub messages: Vec<Message>,
    pub visible_messages: Vec<Message>,
    /// Epoch milliseconds.
    pub last_activity: f64,
}

/// It opens on the run's request as a task turn, in the model's history and the visible
/// transcript alike.
pub fn fresh_run_session(content: impl Into<Value>) -> FreshRunSession {
    let turn = task_turn(content);
    FreshRunSession {
        messages: vec![turn.clone()],
        visible_messages: vec![turn],
        last_activity: sb_rt::date_now(),
    }
}
