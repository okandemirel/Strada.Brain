//! `canvas:user_shapes`. Held for the owner's decision (W10-29): the whole module goes with it.

use sb_js::json::Value;

use super::super::{WebChannel, log_warn, object};

const MAX_SNAPSHOT_UNITS: usize = 256_000;

impl WebChannel {
    pub(super) fn on_canvas_user_shapes(&self, data: &Value) {
        let snapshot = data.get("snapshot").and_then(Value::as_str);
        let Some(snapshot) = snapshot.filter(|snapshot| !snapshot.is_empty()) else {
            log_warn(
                "canvas:user_shapes rejected — missing or invalid snapshot",
                &[],
            );
            return;
        };
        if snapshot.len() > MAX_SNAPSHOT_UNITS {
            return;
        }
        self.emit(
            "canvas:user_shapes",
            object([
                ("type", "canvas:user_shapes".into()),
                ("snapshot", snapshot.clone().into()),
            ]),
        );
    }
}
