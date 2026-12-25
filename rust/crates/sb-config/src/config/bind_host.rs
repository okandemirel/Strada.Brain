//! `config/bind-host.ts`: the address the HTTP listeners bind to.

use std::sync::LazyLock;

use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_js::zod::{self, Schema};
use sb_log::runtime_paths::Env;

use super::config::ConfigError;

/// Today's behaviour, and the default when `BIND_HOST` is unset.
pub const DEFAULT_BIND_HOST: &str = "127.0.0.1";

const HOSTNAME: &str =
    r"^[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)*$";

fn is_host(value: &Value) -> bool {
    static IPV4: LazyLock<Schema> = LazyLock::new(zod::ipv4);
    static IPV6: LazyLock<Schema> = LazyLock::new(zod::ipv6);
    static NAME: LazyLock<Schema> = LazyLock::new(|| zod::string().regex(HOSTNAME, ""));
    [&IPV4, &IPV6, &NAME]
        .iter()
        .any(|schema| schema.safe_parse(value.clone()).is_ok())
}

/// A bare host: an IPv4 address, an IPv6 address, or a DNS label. No scheme, no port.
pub fn bind_host_schema() -> Schema {
    zod::string()
        .trim()
        .min(1)
        .message("BIND_HOST must not be empty")
        .refine(is_host)
        .message("BIND_HOST must be an IP address or a hostname (no scheme, no port)")
}

/// The bind address an environment asks for.
pub fn resolve_bind_host(env: &Env) -> Result<String, ConfigError> {
    static SCHEMA: LazyLock<Schema> = LazyLock::new(bind_host_schema);
    let Some(raw) = env.get("BIND_HOST") else {
        return Ok(DEFAULT_BIND_HOST.to_owned());
    };
    match SCHEMA.safe_parse(Value::from(raw.as_str())) {
        Ok(value) => Ok(value
            .as_str()
            .map(JsString::to_string_lossy)
            .unwrap_or_default()),
        Err(issues) => Err(ConfigError::BindHost {
            shown: json::stringify(&Value::from(raw.as_str())).unwrap_or_default(),
            reason: issues
                .message_of(0)
                .map_or_else(|| "not a host".to_owned(), JsString::to_string_lossy),
        }),
    }
}
