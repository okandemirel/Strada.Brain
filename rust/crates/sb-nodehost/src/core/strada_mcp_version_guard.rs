//! `core/strada-mcp-version-guard.ts`: a vendored copy older than what this program expects is
//! accepted, but said aloud.

use sb_js::json::Value;
use sb_js::number::parse_int;
use sb_js::{DepthGuard, template_string};
use sb_log::{Meta, MetaValue, get_logger_safe};

const MIN_EXPECTED_MCP_VERSION: &str = "0.4.0";

fn parse(v: &str) -> Vec<f64> {
    v.split('.')
        .map(|n| {
            let parsed = parse_int(n, 10);
            if parsed.is_nan() || parsed == 0.0 {
                0.0
            } else {
                parsed
            }
        })
        .collect()
}

/// `warnIfStradaMcpOutdated({ version, path })`.
pub fn warn_if_strada_mcp_outdated(version: &Value, path: Option<&str>) {
    let shown = match version {
        Value::Undefined | Value::Null => "0.0.0".to_owned(),
        other => template_string(other, &mut DepthGuard::new(256)).unwrap_or_default(),
    };
    let (a, b) = (parse(&shown), parse(MIN_EXPECTED_MCP_VERSION));
    for i in 0..3 {
        let (have, want) = (
            a.get(i).copied().unwrap_or(0.0),
            b.get(i).copied().unwrap_or(0.0),
        );
        if have > want {
            return;
        }
        if have < want {
            let meta: Meta = [
                ("vendoredVersion", MetaValue::Data(version.clone())),
                (
                    "expectedAtLeast",
                    MetaValue::Data(MIN_EXPECTED_MCP_VERSION.into()),
                ),
                (
                    "sourcePath",
                    MetaValue::Data(path.map_or(Value::Null, Value::from)),
                ),
                (
                    "fix",
                    MetaValue::Data("update the Strada.MCP submodule in the project".into()),
                ),
            ]
            .into_iter()
            .collect();
            let _ = get_logger_safe().warn(
                "Vendored Strada.MCP is OLDER than this Brain expects — tool metadata/behavior may be stale",
                Some(meta),
            );
            return;
        }
    }
}
