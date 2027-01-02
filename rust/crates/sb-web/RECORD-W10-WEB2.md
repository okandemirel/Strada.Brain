# W10-WEB2 port record: monitor, workspace, canvas, change review and vault routes

- Start: Wed Dec 30 08:33:54 UTC 2026

## Files

All under `rust/crates/sb-web/src/dashboard/`. `workspace_event_json.rs` holds the JSON of the workspace events in each emitter's member order; `test_hooks.rs` (tests only) serves a handler on a loopback port.

| Original | lines | Port |
| --- | ---: | --- |
| src/dashboard/monitor-bridge.ts | 348 | monitor_bridge.rs |
| src/dashboard/monitor-lifecycle.ts | 531 | monitor_lifecycle.rs, workspace_event_json.rs |
| src/dashboard/monitor-read-scope.ts | 99 | monitor_read_scope.rs |
| src/dashboard/monitor-routes.ts | 655 | monitor_routes/mod.rs, monitor_routes/reads.rs |
| src/dashboard/task-workspace-bridge.ts | 176 | task_workspace_bridge.rs |
| src/dashboard/learning-workspace-bridge.ts | 79 | learning_workspace_bridge.rs |
| src/dashboard/workspace-runtime-bridge.ts | 278 | workspace_runtime_bridge.rs |
| src/dashboard/episode-goal-roots.ts | 59 | episode_goal_roots.rs |
| src/dashboard/workspace-routes.ts | 413 | workspace_routes.rs |
| src/dashboard/project-history-routes.ts | 219 | project_history_routes.rs |
| src/dashboard/canvas-routes.ts | 410 | canvas_routes/mod.rs, canvas_routes/listing.rs |
| src/dashboard/canvas-storage.ts | 275 | canvas_storage.rs |
| src/dashboard/server-vault-routes.ts | 595 | server_vault_routes/mod.rs, server_vault_routes/body.rs, server_vault_routes/json_views.rs, server_vault_routes/ws_updates.rs |
| src/dashboard/server-types.ts | 539 | server_types.rs |
| src/dashboard/json-body.ts | 59 | json_body.rs |
| src/dashboard/route-segment.ts | 17 | route_segment.rs |

The originals are 4752 lines; the port is 6529 lines (5696 without blank and comment lines). Tests and the recorder: 7461 lines of Rust and 386 of TypeScript.

## Left out or folded, with the proof run again

- W10-17 (one implementation): `coerceStringArray` of the vault routes is `sb_tools::...::vault_search_tool::string_array` (made public); the workspace routes' two copies of the parameter and path check are one function, `requested_path`.
- W10-21: the `workspace/diff/:taskId` placeholder. `grep -rn "workspace/diff" web-portal/src` finds nothing. The address answers 404 `Workspace endpoint not found`.
- W10-26: `jsonResponse` of the canvas and monitor routes is `send_json` (`grep -rn "^function jsonResponse" src/dashboard`; same single header). The workspace and project-history routes' own `jsonResponse` sends no-cache headers, which `send_json` does not, so those headers are kept.
- W10-30: `monitor:clear` is not forwarded. `grep -rn "monitor:clear" src --include=*.ts` shows no emit; `supervisor-brain.ts:370` says why.

## Owner list, ported as is, each in a block of its own

- W10-08 `monitor_routes/reads.rs`. W10-09 `project_history_routes.rs`. W10-10 `canvas_routes/listing.rs` and the matching methods of `canvas_storage.rs`. W10-12 `server_vault_routes/ws_updates.rs`. W10-14 the two `UNSENT_*` constants of `monitor_bridge.rs`.

## Changed outside this unit's files (additive)

- sb-contracts: `dashboard/task_feed.rs` (new: the task manager's events and recovery calls as traits); `SupervisorComplete.blocked`, `MonitorTaskUpdate.output`, `MonitorMoveTask.review_status`; one field added to an initializer in `tests/workspace_events_test.rs`.
- sb-rt: `Bus::attached` (state keyed by one bus, the original's WeakMap).
- sb-retrieval: `VaultRegistry::pending_registrations` (the vault routes' WeakMap).
- sb-tools: `vault_search_tool::string_array` is public.
- sb-contracts: `MonitorGateResponse.root_id_sent`, the body's `rootId` when its text does not carry it.
- sb-security: `error_text` is public.
- sb-web: `channels/web` `mod transport` is public; `lib.rs` names `dashboard`; dependencies on sb-budget, sb-daemon, sb-learning, sb-nodehost, sb-records, sb-retrieval, sb-tools, and sb-testkit for tests.

## Await points of each async function

Every other function of the unit is synchronous, as in the original.

- `json_body::read_json_body`: each body chunk.
- `monitor_routes`, approve and skip: the body.
- `canvas_routes`, PUT: the body.
- `workspace_routes::list_directory`: realpath of the path, realpath of the root, stat, readdir. `send_file`: the two realpaths, stat, readFile. The file calls are ready at once until `sb_rt` runs file calls off the spine.
- `server_vault_routes::body::read_json_body`: each body chunk.
- `register_vault`: (body before it), `resolveExistingVaultRoot`, `factory.create`. `index_and_watch`, after the answer: `init`, `startWatch`.
- DELETE: `dispose`, not awaited by the request. `canvas`, `regenerate-canvas`, `by-name`, `callers`, `backlinks`, `stats`, `sync`, `file`: the one vault call. `summarize`: `findSymbolsByName`, then `summarizeSymbol` (which awaits `readFile`). `search`: the body, then `query`.

## Differences the types force

- The vault routes take typed vault results: a sync answer always holds `failed`, and a result that is not an object cannot occur.
- `DaemonContext` (`daemon/daemon-cli.ts`) is named as ported in sb-web; `git grep "struct DaemonContext"` finds none on `feat/rust-next`, so `daemonCliContext` is carried as `Any`.

## Recorded and replayed

`rust/fixtures/sb-web/W10-WEB2/record.ts` calls the original's handlers over invented stores and writes `cases.json`: the route probe (caller, status, headers, body, gate events), the monitor bridge's frames for a scripted run, and the canvas rows. `tests/w10_web2_replay.rs` answers the same requests over a loopback server. Clock values and random ids are masked on both sides. The replay holds symlinks, so it is `cfg(unix)`. Recorded again under load (60 busy processes on 4 cores): the same; that was before the rows for refusals were added.

Refusals of the original with no probe row: the workspace routes' 500 `Failed to list directory` and `Failed to read file` and 403 `Access denied` need a file system that refuses a read (recorded and replayed by W12-WEB1); 404 `Diff not found` is left out (W10-21).

Every case of the original test files: `rust/fixtures/sb-web/W10-WEB2/ported-tests.txt`.

## Independent check

An independent checker compared both sides on inputs of its own (1,661 requests over loopback HTTP and 64 scripted bridge runs with 4 seeds; those scripts and their Rust harnesses were not committed) and read each original against its port. Five differences, each repaired with a test (`tests/w10_web2_event_wire_test.rs`; its member-order expectations come from reading the emitters):

- the 503 reason of the monitor routes names the error's own class;
- the member order of `monitor:task_update`, of the supervisor's `progress:narrative`, and of the two `canvas:agent_draw` emitters;
- a gate decision carries the body's `rootId` as it is.

## Known differences that stay

- An empty or unknown `reviewStatus` is stored as the original stores it, but sb-goals reads it back as absent (its type is a closed list), so a later update without a review status writes `none` where the original keeps the old text. The change belongs in sb-goals.
- Vault search: a lone surrogate in `langFilter` or `focusFiles` becomes U+FFFD, since the query holds Rust strings.
- Learning bridge: a `taskId` on `tool:result` is not read; the event type has no such member and nothing under `src` sends one.

## Left as cases

In `ported-tests.txt`: two `monitor:clear` cases (W10-30), and seven cases an earlier unit left for these files, which are still left (they need SupervisorBrain, or the engine, task or agent-runner harnesses): one of `channel.test.ts`, one of `orchestrator.test.ts`, two of `background-executor.test.ts`, three step-DAG cases of `v2-agent-runner.integration.test.ts`.

## Gates

On Linux with Node 26.15.0, from `rust/`: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` are clean. `cargo test --no-fail-fast`: 13669 passed, 1 failed, 13 ignored. The failure is `billed_call_tripwire_test::no_file_outside_the_allowlist_calls_a_provider_directly` over `sb-engine/src/agent_core/engine/review.rs`. This branch changes neither that file nor sb-budget; the test was not run on a checkout of the base alone. `npx vitest run src/tests/provider-key-literals.test.ts` passes. `feat/rust-next` at 47deafd7b is merged; it holds this unit as of 90fcfaa17, before the gate member and probe changes above.


- End: Wed Dec 30 11:41:18 UTC 2026
