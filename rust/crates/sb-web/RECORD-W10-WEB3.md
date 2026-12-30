# Port record: W10-WEB3, the dashboard server and its routes

- Start: Wed Dec 30 18:59:54 UTC 2026

Also new: `dashboard/json_views.rs` (the JSON shapes of lower-crate values) and
`dashboard/clock.rs`.

## Files

| Original | Lines | Rust (crates/sb-web/src) | Lines |
|---|---|---|---|
| daemon/daemon-cli.ts 64-107 | 44 | daemon/daemon_cli.rs | 206 |
| dashboard/server.ts | 1281 | dashboard/server/ | 1371 |
| dashboard/change-review-routes.ts | 550 | dashboard/change_review_routes.rs | 818 |
| dashboard/server-settings-routes.ts | 360 | dashboard/server_settings_routes.rs | 504 |
| dashboard/server-skills-routes.ts | 153 | dashboard/server_skills_routes.rs | 335 |
| dashboard/server-mcp-routes.ts | 76 | dashboard/server_mcp_routes.rs | 144 |
| dashboard/server-personality-routes.ts | 279 | dashboard/server_personality_routes.rs | 378 |
| dashboard/server-provider-routes.ts | 436 | dashboard/server_provider_routes.rs | 783 |
| dashboard/server-system-routes.ts | 747 | dashboard/server_system_routes.rs + server_system_rest.rs | 982 |
| dashboard/server-daemon-routes.ts | 345 | dashboard/server_daemon_routes.rs | 515 |
| dashboard/server-daemon-control-routes.ts | 441 | dashboard/server_daemon_control_routes.rs | 666 |
| dashboard/daemon-jobs.ts | 143 | dashboard/daemon_jobs.rs | 182 |
| dashboard/templates/dashboard.html | 110 | dashboard/templates/dashboard.rs + dashboard.html | 120 |

## Left out or folded

- [W10-20] one reading of the identity query: `query_identity` in `server_provider_routes.rs`,
  which the personality routes call. Proof run again: `sed -n 122,137p
  src/dashboard/server-provider-routes.ts` equals lines 200-215 and 236-251 of
  `server-personality-routes.ts`.
- [W10-26] `jsonResponse` of the change review routes: proof run again, and it is **not**
  `sendJson`. It writes `Content-Type`, `Cache-Control` and `Pragma`; those headers are kept.
- `isReadOnly` (see below).

## Owner list

W10-05: `server_system_rest.rs`, and the marked block in `server_provider_routes.rs`.
W10-08: the monitor arm in `server/router.rs`, `set_workspace_bus`. W10-09: the project
history arm in `server/router.rs`. W10-12: `VaultBroadcast` and the wiring functions in
`server/services.rs`. W10-02: `server/assets.rs`, `templates/dashboard.rs`.

## Proof

- `fixtures/sb-web/W10-WEB3/record.ts` -> `cases.json`, replayed by `tests/w10_web3_replay.rs`:
  every route asked by seven kinds of caller, header traps, falsy and oversized bodies, the
  shared-instance refusals, the redacted configuration and the rate limits under a set clock.
  It listens on loopback, so it does not run through `record.mjs`.
- `fixtures/sb-web/W10-WEB3/record-held-out.ts` (cases in `held-out-cases.ts`) ->
  `held-out.json`, replayed by `tests/w10_web3_held_out.rs`: the independent check. Fourteen
  servers with services registered; each step compares the answer, the calls the services got,
  what nobody caught, and the rows and files left behind.
- `ported-tests.server.txt` and `ported-tests.routes.txt`: every original case ported, none
  left. The two dashboard listener cases `sb-config/W2-CFG1` left are closed there.
- Machine-dependent: nothing recorded. The recording is of a POSIX system.

## Await points

`start(..)` is `await f()` of an async function. Every route answers from a detached task
where the original uses `void` or `.then`.

- `DashboardServer::start`: the two `next_tick`s of `listen`; `start(publish_operator_credential)`.
- `publish_operator_credential`: `start(publish_operator_credential(file))`.
- `withdraw_operator_credential`: the removal's task. `stop`: `start(withdraw)`, then the close.
- Change review: listing and preview await `start(preview_record | preview_undo)`; decisions
  await the body, then `apply_decisions`: `preview_record`, then either
  `keep_changes_exclusive` and `preview_record`, or `apply_undo`, `preview_undo`, `realpath`.
- Daemon routes: update check; webhook body.
- Daemon control: command body, then the command (`stop_agent`, `start_agent`, `send_digest`,
  `notify`, `undo`); consolidation preview; the job's `yield_now` and run.
- MCP reconnect: the reconnect's promise.
- Personality: body, `save_profile`, `delete_profile`, the autonomous mode read and write.
- Provider: the model lists, the switch body and write, one `yield_now` before intelligence
  and capabilities, model refresh, preset body, model scores.
- Settings: body.
- Skills: `set_skill_enabled`, `fetch_registry`, install body, `install_skill_from_repo`.
- System: learning health (`yield_now`), deployment check (`check_readiness`).

## Differences from the original that are known

- Webhook: a `context` that is not an object is passed on as none; the trigger never reads it.
- Provider switch: a `chatId`, `provider` or `model` that is not a string reaches
  `setPreference` as `String(value)`; a `chatId` that `String()` cannot convert gets no answer.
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
- `isHealthy` of a channel, the heartbeat's `isRunning`, the configuration snapshot and the
  autonomy state cannot fail here.
- A trigger or provider name or a chat id with a lone surrogate, in a body, reaches the
  service with U+FFFD; the answer keeps what was asked.
- `stopAgent` gets `force: false` where the original hands on `undefined`.
- The live models handed to `getDynamicModelRankings` have no order; the router only looks a
  provider up in them.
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
- `dashboard/server_types.rs`: `DashboardUserProfileStore` for `UserProfileStore`.
- `Cargo.toml`: `sb-verify` as a dev-dependency only, outside the unit's list, for the
  `TrustKind` a change review test seeds the ledger with.
- `fixtures/sb-config/W2-CFG1/ported-tests.txt`: the two cases closed.

`DaemonConsolidation` has no implementation here: what builds the daemon context gives it.
