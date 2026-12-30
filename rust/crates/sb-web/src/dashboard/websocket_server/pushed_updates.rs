//! Owner list W10-12: the budget in the metrics frame, and frames for the authenticated
//! clients, which the dashboard server's vault updates use. The call that would give the
//! dashboard server this server is missing from the product.

use std::rc::Rc;

use sb_js::json::{Object, Value};

use super::{WebSocketDashboardServer, stamped};

/// `getBudgetSnapshot`; `None` is `undefined`.
pub type GetBudgetSnapshot = Rc<dyn Fn() -> Option<Value>>;

impl WebSocketDashboardServer {
    pub fn set_get_budget_snapshot(&self, get: GetBudgetSnapshot) {
        *self.0.get_budget_snapshot.borrow_mut() = Some(get);
    }

    /// `message` is `{ type, id?, payload? }`.
    pub fn broadcast_authenticated(&self, message: Object) {
        self.send_to_authenticated(&stamped(message));
    }

    /// `this.getBudgetSnapshot?.() ?? null`.
    pub(super) fn budget(&self) -> Value {
        let get = self.0.get_budget_snapshot.borrow().clone();
        match get.and_then(|get| get()) {
            None | Some(Value::Undefined) => Value::Null,
            Some(budget) => budget,
        }
    }
}
