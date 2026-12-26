- Start: Sat Dec 26 10:25:28 UTC 2026

# W10-WEB1: the web channel

Crate `sb-web` (POSIX only, as `sb_js::path` is).

## Files

| Original (lines) | Rust |
|---|---|
| `channel.ts` (3616) | `channels/web/channel/`: `mod` (server), `session`, `delivery`, `confirmations`, `protocol`, `monitor_cache`, `verify_runner`, `inbound/*`, `http/*` |
| `identity-issue-limiter.ts` (40) | `channels/web/identity_issue_limiter.rs` |
| `web-attachment-store.ts` (812) | `channels/web/web_attachment_store.rs` |
| `ws-protocol.ts` (129) | `channels/web/ws_protocol.rs` |
| `static/index.html` (48) | `channels/web/static/` (embedded with `include_bytes!`) |
| `index.ts` (1) | not ported (W10-21) |

New code with no source file: `channels/web/transport/` stands for Node's `http` server and
`ws` 8.23.1 as the channel configures them, down to the bytes (`parser.rs` follows llhttp
9.5.0 with Node's limits); `node_bytes.rs` for `Buffer` and `crypto` helpers.

In `rust/crates/sb-web/src`: 8852 lines, 7685 without blank and comment lines. Tests and
recorders (`tests/`, the `.ts` files of the fixtures): 9388 lines.

Test hooks (`cfg(any(test, feature = "test-hooks"))`, never in the product build):
`channel/test_hooks.rs`, `set_static_dir`, the store's before-insert, after-open and
idle-sweep hooks, a proxy-only entry, the link signature, identity resolution, the bound
address.

## Added to lower crates (additive)

- `sb-security` `security/open_no_follow.rs`: `pub fn nofollow_flag() -> i32`.
- `sb-js` `uri.rs`: `SearchParams::delete`.

## Left out or folded, with the proof run again

- W10-11 (`canvas:save`, `code:accept_diff`, `code:reject_diff`, `code:request_file`): no
  sender in `web-portal/src`; outside `channel.ts` the names appear only as types in
  `workspace-events.ts`, and no bus listener names them.
- W10-17: the no-follow flag is the one in `sb-security`.
- W10-18: retry, resume and cancel are one function (`inbound/monitor.rs::on_task_event`).
- W10-21: `index.ts`; `grep -rn "channels/web/index" src` finds nothing.
- W10-30: `monitor:clear` has no branch of its own; no product code emits it
  (`supervisor-brain.ts:370`). `monitor-bridge.ts` still names it in its list of forwarded
  events, and only tests emit it.

## Held for the owner, ported as it is, each in its own block

- W10-14: `UNSENT_CACHEABLE_TYPES` in `monitor_cache.rs`.
- W10-16: `inbound/control.rs`.
- W10-29: `inbound/canvas.rs`.

## Await points

`f().await` of an original `await` is `start(f()).await`. Only these suspend:

| Function | Awaits, in order |
|---|---|
| `connect` | the `listen` call: one turn for `listening` |
| `disconnect` | the server's `close` |
| `broadcast_build_status` | the provider |
| `request_confirmation` | the answer |
| `consume_post_setup_bootstrap` | started, not awaited; the handler's end only logs |
| `check_task_ownership` | the owner resolver |
| `check_monitor_task_ownership`, `allow_chat_command` | `check_task_ownership` |
| `handle_ws_message` | the handler of the frame's type |
| `on_chat_message` | `allow_chat_command` (when there is text); the message handler is started |
| `on_cancel_task`, `on_move_task`, `on_task_event`, `on_gate_control` | the ownership check (when there is a task id) |
| `on_check_criterion` | ownership; the run is started |
| `run_verification` | one turn for `fs.access` |
| `on_gate_decision` | ownership |
| `handle_http` | the route's handler |
| `serve_static` | one turn for `stat`, one for `open`, one per read |
| `serve_attachment` | the stream |
| `serve_build_status` | the single-flight measurement or the provider |
| `proxy_to_dashboard` | the body, the request, the response text |

Sends, streaming calls and `send_attachment` await nothing, as in the original.

## Proof

- `fixtures/sb-web/W10-WEB1/`: `record.ts` runs the original and `scenarios.ts` (30
  scenarios: frames, close codes, HTTP bytes, handler calls, bus events, logs);
  `tests/w10_web1_scenarios.rs` runs the same on the port. `record.ts` listens on loopback,
  so it fences the network itself instead of running through `record.mjs`.
- `held-out.ts` and `held-out.json`: 7 scenarios of the independent check. `record.ts` takes
  the scenarios module as its second argument.
- `portal.ts`: every file, page and `/api/` path of the built portal, and a chat, compared
  byte for byte (not committed as a fixture: it follows the portal build).
- `ported-tests.txt`: every original case; a case that asserts through another door says
  `adapted:`.

## Gates (Linux, Node 26.15.0, debug info off for disk room)

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast` (workspace): 5710 passed, 0 failed, 7 ignored.
- `cargo clippy -p sb-web -- -D warnings`: clean.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

## Differences that remain

- A lone surrogate becomes `U+FFFD` in inbound and outgoing attachment names, the feedback
  `messageRef`, and the refusal texts of typed commands and `provider_switch`.
- The uptime of `/health` can differ in its last digits (`sb-rt` `exec.rs` uses
  `as_secs_f64`; a shared crate, left as it is).
- `Connection: close` in a trailer with another request in the same write: Node answers 400
  after the 200, the port closes.
- An upgrade request with a body is handed over after the body, Node at once.
- `run_verification` waits one tick for `fs.access`, not a whole turn of the loop.
- The buffered-read limit is tested as a counter only; a failing `TCP_NODELAY` has no test.
- The verify child takes no `shell` option (it is for `npm.cmd`; the crate is POSIX only).

## Waiting

- Opening the portal in a real browser.
- Windows: file cases, and the `npm.cmd` shell spawn.
- macOS run of the tests; watch the steps where the server refuses while client bytes are
  still unread (431, 413, bodies over 64 KiB).
- Cases of `orchestrator.test.ts` and `background-executor.test.ts`: `sb-agent` and
  `sb-tasks` are not on this base.
- End: Sat Dec 26 13:54:57 UTC 2026
