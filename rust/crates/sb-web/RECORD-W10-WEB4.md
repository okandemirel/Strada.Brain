# W10-WEB4 port record: Prometheus metrics and the opt-in WebSocket dashboard

- Start: Wed Dec 30 12:02:01 UTC 2026

## Files

All under `rust/crates/sb-web/src/dashboard/`.

| Original | lines | Port |
| --- | ---: | --- |
| src/dashboard/prometheus.ts | 578 | prometheus/{mod,registry,process,plugins,timing}.rs, prometheus/info.html |
| src/dashboard/websocket-server.ts | 559 | websocket_server/{mod,commands,pushed_updates,origins,token}.rs; test_hooks.rs (tests only) |
| src/dashboard/templates/ws-dashboard.html | 249 | templates/ws_dashboard.rs and a byte copy of the page |

`listener.rs` holds the server object both servers start and stop, `reply.rs` what both answer with, `plugins_stats.rs` the W10-31 type, `listener.rs` the server object both make at a start and drop at a stop. `registry.rs` is the part of prom-client 15.1.3's registry and text format that the exporter uses.

The originals are 1386 lines; the port's Rust is 2176 lines. Tests are 2589 lines of Rust, the two recorders 1833 of TypeScript.

## Changed outside the unit's files (additive, all in this crate; no lower crate changed)

- `channels/web/transport/ws.rs`: `WsEvents::error` (by default `gone`, so the web channel is unchanged), `handle_upgrade_at` with ws's `path` option, and ws's own message for each broken frame.
- `channels/web/transport/http.rs`: `Server::listen_without_upgrade` and `Server::close_all_connections`.
- `channels/web/transport/parser.rs`: `Parser::ignoring_upgrade`. A server with no upgrade listener reads an upgrade request as any other, then drops what is left of the same read, as Node 26.15.0 does.
- `dashboard/mod.rs`: the module lines. `Cargo.toml`: `libc`.
- `fixtures/sb-config/W2-CFG1/ported-tests.txt`: its two bind-host rows for these servers now point at this unit's tests.
- `grafana-dashboard.json`: the `heap_used` and `heap_total` targets of "Memory Usage" and the panel "Node.js Event Loop Lag" are removed.

## Left out, with the proof run again

- W10-15: `recordMessage`, `recordToolCall`, `recordTokens`, `resetMetrics` of the exporter. `sed -n 344,359p src/dashboard/prometheus.ts` still says nothing could reach them. A search for callers finds only `recordMessage()` on the `MetricsCollector` (orchestrator.ts, message-router.ts), a different class, which is ported.

## Dropped, as decided: the series of the Node process

`nodejs_eventloop_lag_seconds`, `_min_seconds`, `_max_seconds`, `_mean_seconds`, `_stddev_seconds`, `_p50_seconds`, `_p90_seconds`, `_p99_seconds` (all under `nodejs_eventloop_lag`); `nodejs_active_resources`, `nodejs_active_resources_total`, `nodejs_active_handles`, `nodejs_active_handles_total`, `nodejs_active_requests`, `nodejs_active_requests_total`; `nodejs_heap_size_total_bytes`, `nodejs_heap_size_used_bytes`, `nodejs_external_memory_bytes`, `nodejs_heap_space_size_total_bytes`, `nodejs_heap_space_size_used_bytes`, `nodejs_heap_space_size_available_bytes`; `nodejs_version_info`; `nodejs_gc_duration_seconds`; and the samples `strada_memory_usage_bytes{type="heap_total"}` and `{type="heap_used"}`.

The info page no longer names `nodejs_eventloop_lag_seconds`, `nodejs_gc_duration_seconds` or the two heap types. `strada_memory_usage_bytes{type="external"}` is kept and is 0.

The `process_*` series stay: CPU (user, system, total), start time, resident memory, and on Linux virtual memory, heap (`VmData`, which is what prom-client reads), open and maximum file descriptors.

## Owner list, ported as is, each in a module or block of its own

W10-04 `websocket_server/`. W10-12 `websocket_server/pushed_updates.rs`. W10-13 `websocket_server/commands.rs`. W10-31 `plugins_stats.rs`, `prometheus/plugins.rs`. W10-32 `prometheus/timing.rs`.

## Known differences

- A token object whose `length` is at least 2^32 is taken to make the conversion throw. Where Node starts to throw there depends on the machine. A `length` longer than the token is answered "Invalid token" without building the buffer.
- An `Unknown command: …` answer to a message whose `id` nests about 5,600 arrays or more: the original sends nothing, the port sends the answer.
- `PrometheusMetrics::getMetrics` called and not awaited, with a tool call recorded in the same turn: the original's text can hold that observation, the port's holds what was there at the call. Nothing outside the exporter calls it.
- `getMemoryStats` is the only thing that can fail a scrape; the original's case fails the registry instead.

## Await points

Every other function of the unit awaits nothing and is a `fn`.

- `PrometheusMetrics::start`: an impossible port, one turn before the rejection; else one tick for the lookup, then `bind`, then one tick for `listening` or for the failed listen. Stopped before the last, it never settles, a later start or not.
- `PrometheusMetrics::handle_request`: `get_metrics` for `/metrics` only.
- `PrometheusMetrics::get_metrics`: updates at the call, answers one turn later.
- `PrometheusMetrics::stop`: the server's close, one tick where nothing is open; without a server, none.
- `WebSocketDashboardServer::start`: as above, but a failed listen is uncaught and never settles.
- `WebSocketDashboardServer::stop`: the server's close as above, then one turn (`Promise.all`).
- `run_command` (detached, `handleCommand`): the handler's result; none where the handler itself throws.

## Recordings and tests

- `rust/fixtures/sb-web/W10-WEB4/record.ts` writes `cases.json`. It listens on loopback, so it is run directly and not through `record.mjs`; the command is at its head.
- `w10_web4_replay.rs` plays the same steps against the port. `w10_web4_process.rs` holds the start failures, the origin split and, on Linux only, the `process_*` series. `w10_web4_ported.rs` holds the original's cases; `fixtures/sb-web/W10-WEB4/ported-tests.txt` lists all of them and the two bind-host cases W2-CFG1 left.
- Independent check: `held-out.json` is written by `record-held-out.ts`, made from `record.ts` with other inputs and a few more kinds of step (several writes on one connection, several frames in one write, a client that leaves a close unanswered, stop and start again). `w10_web4_checker.rs` replays its runs, `w10_web4_checker_lifecycle.rs` its calls that are not waited for.

Both recordings were made again with 50 busy processes on 4 cores, and the replays passed against that output too.

## Waits for a macOS run

- The tests, run there again.
- The `process_*` series of macOS: resident memory is read with `proc_pidinfo`, which was not compiled here. The recording holds Linux's series only.

## Gates, on Linux with Node 26.15.0

On the merge of origin/feat/rust-next at 041dc0be: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy -p sb-web --lib -- -D warnings` (without `test-hooks`), `cargo test --no-fail-fast`, and `npx vitest run` of `provider-key-literals.test.ts` and `monitoring-contract.test.ts` (which reads the Grafana dashboard's mount) all pass. `cargo test` ran without debug information and incremental builds, to fit the disk.

On the last merge, 5d5ab6a3, which changes two fixture files of sb-channels: `cargo fmt --check`, the workspace clippy and `cargo test -p sb-channels` pass.

- End: Wed Dec 30 15:42:23 UTC 2026
