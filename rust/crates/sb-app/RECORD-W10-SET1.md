- Start: Sat Dec 26 10:25:50 UTC 2026

# W10-SET1: web setup wizard, doctor, status report, provider configuration

## Files (all under `src/core/`, lines of Rust, then the original)

| Rust | Lines | Original |
|---|---|---|
| `setup_wizard/mod.rs` (state, dependencies) | 224 | `setup-wizard.ts` (1857) |
| `setup_wizard/env_schema.rs` | 201 | |
| `setup_wizard/env_lines.rs` | 377 | |
| `setup_wizard/save.rs` | 531 | |
| `setup_wizard/handoff.rs` | 289 | |
| `setup_wizard/server.rs` | 700 | |
| `setup_wizard/static_pages.rs` | 110 | |
| `setup_wizard/project.rs` | 361 | |
| `setup_wizard/providers.rs` | 356 | |
| `setup_wizard/js.rs` (reading a JSON value as JavaScript does) | 71 | |
| `setup_doctor.rs` | 842 | `setup-doctor.ts` (480) |
| `status_report.rs` | 553 | `status-report.ts` (224) |
| `response_provider_preflight.rs` | 253 | `response-provider-preflight.ts` (193) |
| `provider_config.rs` | 170 | `provider-config.ts` (131) |
| `chain_readiness.rs` | 137 | `chain-readiness.ts` (120) |

## Changes to lower crates (additive)

- `sb-contracts`, `IAIProvider::last_health_detail`, default `None`.
- `sb-providers`, the OpenAI provider answers it with `get_last_health_detail()`.

## Passed in, not read from the process

`WizardDeps` and `DoctorDeps` carry the environment, the module folder, the preflight, the
providers' HTTP, `spawnSync`, the sign-in starts, the UUID and the log. `node_version` of the
doctor is `process.versions.node` of the Node the launcher runs; composition passes it.
`WizardDeps::use_providers` exists under `test-hooks` only.

## Folded, with proof

- [W10-17] static folder lookup: `sed -n 61,71p src/core/setup-wizard.ts; sed -n 98,100p
  src/core/setup-wizard.ts; sed -n 184,192p src/channels/web/channel.ts` show the same lookup over
  different folders. `static_pages.rs` calls `sb_config::common::web_static_dir` with the
  wizard's three folders.
- [W10-34] install request check: `sed -n 1450,1487p src/core/setup-wizard.ts` is the second copy of
  the checks of the MCP install route; `project.rs` holds one (`install_request`,
  `unity_project`), each route keeps its own messages and order.
- [W10-34] updater construction (`src/index.ts` 299-307 and 395-403) and process check
  (`src/core/auto-updater.ts` 440-449): `sed` shows the copies in files that are not this unit's.
  The doctor's updater has its own fixed configuration and is built in `setup_doctor.rs`.

## Left out

Nothing of the six files. The preflight has no dispose step: no provider of the port has one.

## Await points of the async functions

Where the original awaits an async method or function, the port awaits `start(..)` of it. Parts
split off one original function (`configured_checks`, `provider_check`, `check_chain`, `persist`,
`serve`, `respond`, `answer`) are awaited directly, so a split adds no turn.

- `SetupWizard::start`: `listen`, then `wait_for_completion`.
- `listen`: the bind. `shutdown`: the closed promise. `wait_for_completion`: the completion.
- `serve`, `respond`, `answer`, `handle_request`: the connection, the body and the route handler.
  `RequestBody::invited` waits one turn of the connection so that `100 Continue` is written first;
  `RequestBody::read` waits for each frame.
- `handle_setup_provider_models`: all probes started first, then awaited together.
  `handle_setup_provider_models_probe`: the body, one probe.
  `probe_provider_models`: a race of the listing and the 8 s timer.
- `handle_openai_subscription_status`: the auth inspection. The two sign-in routes: the login start.
  The Claude status route awaits nothing.
- `handle_install_mcp`, `handle_install_dep`: the body, the install.
- `handle_save_config`: the body, the preflight (`check_chain`), then `persist`: the `.env` write.
- `collect_doctor_report`: its only wait is the preflight. `run_doctor_command`: the report.
- `gather_status_report`: the health probe (the request, then the body).
- `preflight_response_providers`: each provider's health check in turn.

## Dependencies

`sb-app` now uses `sb-acceptance`, `sb-providers`, `sb-retrieval`, `sb-sqlite` and the third-party
`hyper`, `hyper-util` and `http-body-util`, which `sb-channels` already brought into the workspace;
`Cargo.lock` gains only these lines under `sb-app`. No merged crate serves HTTP as Node's
`http.createServer` does, so the server is this unit's own.

## Differences from the original that remain

All are at the edge of HTTP, and none is reached by the setup pages. hyper gives no way to them.

- The size of a chunk is written in capital hex digits.
- An HTTP/1.0 request is answered as `HTTP/1.0`; Node answers `HTTP/1.1` with `Connection: close`.
  An HTTP/1.0 keep-alive is echoed.
- A `#fragment` of a request target is dropped.
- `100 Continue` is not sent for a request with no body, or when `Expect` has other words too.
- A bare 400 or 431 reply adds `Content-Length: 0`.
- From reading only: Node drops headers past about 1,000; here they are kept.
- The port is a `u16`.

## Proof

- Recorded from the original with Node 26.15.0 (`rust/fixtures/sb-app/W10-SET1/`): a whole setup
  with its `.env` and provider calls, status read-outs, doctor runs. Replayed by the
  `w10_set1_*_replay.rs` tests.
- Original cases: 102 of 102 ported (`ported-tests.txt`); no earlier unit had left one for these
  files.
- Independent check, held-out inputs (`heldout-*`, `w10_set1_heldout_*.rs`): 245 wizard, 115 status
  and 77 doctor cases and the shared functions. It repaired: keys and auth files that are not text,
  long log details, HTTP edges (`100 Continue`, 417, methods, header limits), health files shaped as
  arrays, values with no text; and removed an unused indirection of the preflight.
- Odd campaign rows and the other errors of `listen` were compared by unit W12-WEB1 (F184.2).

## Waiting for macOS and Windows

Drive letters and separators in the path checks, folder browsing and Unity detection on both, and
the doctor and wizard replays on macOS (they are `cfg(unix)`, recorded on Linux).

## Gates, on the final code (Linux)

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass.
- `cargo test --no-fail-fast`, whole workspace: 11625 passed, 0 failed, 12 ignored (none in this unit).
- `npx vitest run src/tests/provider-key-literals.test.ts`: pass.

- End: Sat Dec 26 13:47:15 UTC 2026
