//! The fields of logging, the web channel, the bind address and plugins.

use sb_js::json::Value;
use sb_js::zod::{self, Schema};

use super::super::parse::{comma_list, port};
use crate::config::bind_host::{DEFAULT_BIND_HOST, bind_host_schema};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("logLevel", log_level().default_value("info")),
        ("logFile", zod::string().default_value("strada-brain.log")),
        ("webChannelPort", port().prefault("3000")),
        ("bindHost", bind_host_schema().prefault(DEFAULT_BIND_HOST)),
        (
            "pluginDirs",
            comma_list().transform(|v, _| match v {
                Value::Undefined => Value::Array(Vec::new()),
                list => list,
            }),
        ),
    ]
}

fn log_level() -> Schema {
    zod::enumeration(["error", "warn", "info", "debug"])
}
