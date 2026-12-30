# Port record: W10-WEB3, the dashboard server and its routes

- Start: Wed Dec 30 18:59:54 UTC 2026

## Differences from the original that are known

- Webhook: a `context` that is not an object is passed on as none; the trigger never reads it.
- Provider switch: a `chatId`, `provider` or `model` that is not a string reaches
  `setPreference` as `String(value)`.
- Webhook trigger: a non-string `action` is turned into text when it is queued.
- Learning health: the answer for a failed module import is left out; a Rust module cannot
  fail to import.
- `isReadOnly` is not kept: the server stores it and nothing reads it.
- Skill install: a registry name that every object inherits (`constructor`, `__proto__`, …)
  is installed from the text `"undefined"`, which is refused as the original refuses the
  value `undefined`.
- Skill install: a `repo` that is not a string is turned into text before the installer
  checks it.
- Config redaction: where `sanitizeSecrets` cannot run a pattern the value becomes `***`,
  and an object that `String()` cannot convert masks as `***`. No configuration snapshot
  holds either.
- Budget push: a snapshot that cannot be read is sent as `null`; the original throws inside
  the WebSocket server.
- `read_json_body` is awaited directly, as the other dashboard routes of this crate do.

## Changes to files of other units

- `channels/web/transport/http.rs` (W10-WEB1): `Response::set_header`; `write_head` merges
  the headers set before it.
- `channels/web/channel/mod.rs` (W10-WEB1): `client_count`.
- `sb-contracts` `channels/channel_interface.rs` (lower crate, additive):
  `IChannelAdapter::client_count`, `None` by default.
- `dashboard/server_types.rs` (W10-WEB2): the readiness checker is `DaemonReadiness`;
  provider descriptors and capabilities are typed; `DashboardUserProfileStore` sets the
  persona; the daemon context, job registry, `env` and `machine` fields;
  `has_dynamic_scores`; `list_recoverable_tasks`, empty by default.
- `tests/w10_web2_*`: the `RouteContext` constructors name the new fields.
