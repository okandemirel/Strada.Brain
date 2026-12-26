//! What the collaborators of a scenario were asked and what was logged, in one order.

use std::cell::{Cell, RefCell};

use sb_js::JsString;
use sb_js::json::Value;

/// The calls and log lines, in the order they happened.
#[derive(Default)]
pub struct Journal {
    entries: RefCell<Vec<Value>>,
    marks: Cell<u64>,
}

impl Journal {
    fn marker(&self) -> String {
        format!("##mark {}", self.marks.get())
    }

    /// Take over what was logged since the last mark, then make a new one.
    pub fn sync(&self) {
        let logger = sb_log::logger().expect("a logger");
        let ring = logger.ring_buffer();
        let mark = JsString::from(self.marker().as_str());
        if let Some(at) = ring.iter().rposition(|e| e.message == mark) {
            for entry in ring.iter().skip(at + 1) {
                let level = format!("{:?}", entry.level).to_lowercase();
                self.entries.borrow_mut().push(Value::Array(vec![
                    "log".into(),
                    Value::from(level.as_str()),
                    Value::String(entry.message.clone()),
                    entry.meta.clone().map_or(Value::Null, Value::Object),
                ]));
            }
        }
        self.marks.set(self.marks.get() + 1);
        logger.debug(self.marker().as_str(), None).expect("a mark");
    }

    pub fn push(&self, items: Vec<Value>) {
        self.sync();
        self.entries.borrow_mut().push(Value::Array(items));
    }

    pub fn start(&self) {
        self.sync();
        self.entries.borrow_mut().clear();
    }

    pub fn take(&self) -> Vec<Value> {
        self.sync();
        std::mem::take(&mut self.entries.borrow_mut())
    }
}
