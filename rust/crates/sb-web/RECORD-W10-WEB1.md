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
`ws` 8.23.1 as the channel configures them, down to the bytes; `node_bytes.rs` for `Buffer`
and `crypto` helpers.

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
| `serve_static` | `is_servable_file`, the stream |
| `serve_attachment` | the stream |
| `serve_build_status` | the single-flight measurement or the provider |
| `proxy_to_dashboard` | the body, the request, the response text |

Sends, streaming calls and `send_attachment` await nothing, as in the original.

## Proof

- `fixtures/sb-web/W10-WEB1/`: `record.ts` runs the original and `scenarios.ts` (30
  scenarios: frames, close codes, HTTP bytes, handler calls, bus events, logs);
  `tests/w10_web1_scenarios.rs` runs the same on the port. `record.ts` listens on loopback,
  so it fences the network itself instead of running through `record.mjs`.
- `portal.ts`: every file, page and `/api/` path of the built portal, and a chat, compared
  byte for byte (not committed as a fixture: it follows the portal build).
- `ported-tests.txt`: every original case.

## Differences that remain

- `Attachment.name` is a `String`: a lone surrogate left by the 255-unit cut is `U+FFFD`.
- The refusal reason of `provider_switch` shows a lone surrogate as `U+FFFD`.
- Pipelined HTTP requests on one connection are handled one after another.
- The verify child takes no `shell` option (it is for `npm.cmd`; the crate is POSIX only).

## Waiting

- Opening the portal in a real browser.
- Windows: file cases, and the `npm.cmd` shell spawn.
- macOS run of the tests.
- Cases of `orchestrator.test.ts` and `background-executor.test.ts`: `sb-agent` and
  `sb-tasks` are not on this base.
