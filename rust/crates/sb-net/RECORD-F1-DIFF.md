- Start: Sat Dec 26 07:27:46 UTC 2026

# F1-DIFF: differences between the port and the original

Test paths are under `rust/crates/`, fixtures under `rust/fixtures/<crate>/F1-DIFF/`.

| item | on the base | now | guarded by |
|---|---|---|---|
| 1 `NODE_USE_ENV_PROXY` | open | closed for `fetch`; see below | `sb-net/tests/f1_diff_node_env_proxy.rs` |
| 2 deflate text | open | closed | `sb-net/tests/f1_diff_inflate.rs` |
| 2 proxy hang-up text, a reset during the handshake | open | closed, but see item 2 | `sb-net/tests/f1_diff_hang_up.rs` |
| 2 lone surrogates | open | closed | `sb-net/tests/f1_diff_thrown.rs` |
| 2 numeric error codes | open | closed | `sb-net/tests/f1_diff_pinned_code.rs` |
| 2 extra connection | open | closed | `sb-net/tests/f1_diff_spare.rs` |
| 2 slow `w2_net_wire` | open | 61 s to 11 s, same checks | `sb-net/tests/w2_net_wire.rs` |
| 3 abort after the body arrived | open | closed | `sb-net/tests/f1_diff_abort.rs` |
| 4 tool call without `id`, arguments not an object | open | **left**, see below | none |
| 5 learning queue after a failure | open | closed | `sb-learning/tests/f1_diff_queue_order.rs` |
| 6 `AbortSignal::timeout` | open | closed, but see below | `sb-rt/tests/f1_diff_timeout.rs` |
| 7 `make_dirs` loop | closed | unchanged | `sb-log/tests/make_dirs.rs` |
| 8 numeric `version` | open | closed, but see below | `sb-app/tests/upd_replay.rs`, `a_remote_version_is_handed_out_as_the_manifest_holds_it` |
| 9 Discord: answers that are no JSON | open | closed | `sb-channels/tests/discord_rest_f1_diff.rs` |
| 9 Discord: reset connection | open | closed | `sb-channels/tests/discord_rest_f1_diff.rs` |
| 9 Discord: no gateway hello | open | closed | `sb-channels/tests/wire_w3_ch2.rs`, the hello scripts |
| 9 Discord: resume close code | open | closed | `sb-channels/tests/wire_w3_ch2.rs`, `reconnect`, `zombie` |
| 9 Discord: interaction callbacks | open | closed | `sb-channels/tests/discord_rest_f1_diff.rs` |
| 9 Discord: order, waits and route of the REST requests | open | closed | `sb-channels/tests/discord_rest_f1_diff.rs`, `discord_route_f1_diff.rs` |
| 9 Discord: gateway after a reset, a broken frame, a 4200 | open | closed | `sb-channels/tests/wire_w3_ch2.rs`, `reset`, `broken`, `close-4200` |
| 10 Slack: `respond` redirects | open | closed | `sb-channels/tests/slack_http_f1_diff.rs` |
| 10 Slack: refused connection | open | closed, but for mixed failures | `sb-channels/tests/slack_http_f1_diff.rs` |
| 11 folder error of `skill_config.rs` | open | closed | `sb-extensions/tests/f1_diff_skill_config.rs` |

## What was changed

- 1: `fetch` reads the proxy variables as Node does at its start (`common/env_proxy.rs`).
- 2, deflate: zlib's words, from `zlib-rs` used directly (`net/decode.rs`); `flate2` keeps its
  backend, since another one changes what every crate compresses to.
- 2, hang-up: a proxy's end that comes with its 200 is found before TLS starts, and a reset during
  the handshake is worded as a reset (`net/connect.rs`, `common/env_proxy.rs`).
- 2, surrogates: `syscall` and `hostname` of a thrown error are UTF-16 text (`net/thrown.rs`).
- 2, codes: a `DOMException` of the pinned transport keeps its number.
- 2, connection: after it destroys a connection, the pinned client opens one anew (`net/fetch.rs`).
- 2, test: the wire cases run eight at a time.
- 3: a body counts as following the abort signal until its end has been read (`net/fetch.rs`).
- 5: the queue lets six more async turns pass after a failed item (`learning_queue.rs`).
- 6: the timer of `AbortSignal::timeout` is unreferenced (`sb-rt/src/abort.rs`).
- 8: the remote version is handed on as the JSON value it is (`auto_updater`).
- 9 and 10: see below (`sb-channels`, `discord/twilight/` and `slack/bolt/`).
- 11: the folder is made as `fs/promises` makes it (`skill_config.rs`).

## Item 1: what wins

Node acts on the variable at its start, and only on the exact value `1`. The product's
`installEnvProxy` then installs nothing for any value that is not blank. So with `1` Node's own
proxy applies to `fetch`, with another non-blank value nothing is proxied, and with a blank value
the product's route is installed. Node's route differs from the product's: lower-case names win
even when empty, loopback is not exempt, and a bare `host:port` stops the start.

- `global_dispatcher()` reads the process's variables at first use (`use_node_env_proxy`).
- With a value Node would not start with, every `fetch` fails and nothing is sent. The port has no
  startup step that could end the process as Node does.
- `http` and `https` of `node:http` are proxied by Node too. The product's own code makes no request
  through their global agent: Slack has its own agent, and the bot library of Telegram too.
- `@discordjs/rest` sends through npm undici's global dispatcher, which on Node 26 is the one `fetch`
  uses. Its requests go through the proxy with `1` and by the product's route alike, and so do the
  port's (`Client::request`; `sb-channels/tests/discord_route_f1_diff.rs`). The gateway goes direct.

## Item 2: the hang-up

An end that comes within 2 ms of the proxy's 200 is `socket hang up` here. Node draws the line at its
own event loop: an end 1 ms later mostly has the other text there. Ends at once and from 3 ms on agree.

## Item 4: why it was left

`ToolCall` in `sb-contracts` has `id: String` and an object for `input`. Matching the original needs
`id` optional and `input` any JSON value. `sb-kernel` works on `ToolCall`s
and its tests build them, and that crate belonged to a parallel unit. The port's side is `sb-providers`, `openai/mod.rs` (`tool_call_of`,
`parse_tool_arguments`) and `openai/history.rs` (`function_call`).

## Item 7: proof it was closed

`walk` in `sb-log/src/node_fs.rs` asks for a folder once more only (`asked`).
`cargo test -p sb-log --test make_dirs` passes (4 tests, those under `/proc` on Linux only).
The records of W4-REC1 and W2-LAUNCH still describe the old loop.

## Items 9 and 10

- `twilight-gateway` and `twilight-http` are gone: the gateway is the port's own code over
  `tokio-tungstenite`, REST runs over sb-net's undici. Twilight fixes the resume code at 4000 and
  loses the status of an answer that is no JSON. `twilight-http-ratelimiting` is gone too: it lets
  another request go before one that is sent again, and makes the routes of a channel wait for each
  other. `twilight/limits.rs` is the library's `SequentialHandler`.
- Addresses of one name that fail in different ways are all still called `ECONNREFUSED`; Node words
  each one. Through a proxy, and on Socket Mode's own socket, the host is still named.
- From the libraries' source, not recorded: the order of mixed IPv4 and IPv6 addresses, a gateway
  whose name cannot be looked up for the moment, the up to 1.5 s more that an identify waits.
- A 4200 close sent by the gateway, a reset and a broken frame are recorded: `close-4200`, `reset`,
  `broken`.
- The hello test waits 7 s through a test hook; the 60 s are checked as a constant.
- `wire_w3_ch2.rs` reads 4200 as 4000 in the older scripts, as `wire.mjs` does.

## Other differences the check left

- Item 6: a main future that waits only for the timeout signal still goes on after it fires, where
  Node ends. Nothing in the product calls `idle` yet.
- Item 8: a version holding half a surrogate pair shows as U+FFFD in the notice text.
- Item 9: gateway socket errors are not worded as `ws` words them; the User-Agent has no Node
  version; the library's own limit for deleting old messages is not ported (the port sends no
  DELETE); a shard that closes while it waits to identify was not examined.

## Changed outside the named crates

- `sb-contracts`: `ErrorClass::DomException { code }` (item 2); `latest_version` is a JSON value
  (item 8).
- `rust/Cargo.toml`: `zlib-rs` is a workspace dependency (item 2).
- The older recorded Slack redirect cases gained `authorization: null`; their other values are
  unchanged.

## System-specific

- `sb-log/tests/make_dirs.rs`: the `/proc` tests are Linux only.
- `sb-channels/tests/slack_http_f1_diff.rs`: the case with two addresses is Linux only.
- `sb-net` reads the real process environment at the first `fetch`: a test run started with
  `NODE_USE_ENV_PROXY=1` and a proxy set sends the local fakes through it, as Node would.

- End: Sat Dec 26 12:14:21 UTC 2026
