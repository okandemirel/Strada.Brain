- Start: Sat Dec 26 07:27:46 UTC 2026

# F1-DIFF: differences between the port and the original

Test paths are under `rust/crates/`, fixtures under `rust/fixtures/<crate>/F1-DIFF/`.

| item | on the base | now | guarded by |
|---|---|---|---|
| 1 `NODE_USE_ENV_PROXY` | open | closed for `fetch`; see below | `sb-net/tests/f1_diff_node_env_proxy.rs` |
| 2 deflate text | open | closed | `sb-net/tests/f1_diff_inflate.rs` |
| 2 proxy hang-up text | open | closed | `sb-net/tests/f1_diff_hang_up.rs` |
| 2 lone surrogates | open | closed | `sb-net/tests/f1_diff_thrown.rs` |
| 2 numeric error codes | open | closed | `sb-net/tests/f1_diff_pinned_code.rs` |
| 2 extra connection | open | closed | `sb-net/tests/f1_diff_spare.rs` |
| 2 slow `w2_net_wire` | open | 61 s to 11 s, same checks | `sb-net/tests/w2_net_wire.rs` |
| 3 abort after the body arrived | open | closed | `sb-net/tests/f1_diff_abort.rs` |
| 4 tool call without `id`, arguments not an object | open | **left**, see below | none |
| 5 learning queue after a failure | open | closed | `sb-learning/tests/f1_diff_queue_order.rs` |
| 6 `AbortSignal::timeout` | open | closed | `sb-rt/tests/f1_diff_timeout.rs` |
| 7 `make_dirs` loop | closed | unchanged | `sb-log/tests/make_dirs.rs` |
| 8 numeric `version` | open | closed | `sb-app/tests/upd_replay.rs`, `a_remote_version_is_handed_out_as_the_manifest_holds_it` |
| 11 folder error of `skill_config.rs` | open | closed | `sb-extensions/tests/f1_diff_skill_config.rs` |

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
  through their global agent (`app.ts` of Slack sets `proxy: false` and its own agent); only
  third-party SDKs could, and the port's clients of those services are not SDK ports of that kind.
  Nothing was changed for them.

## Item 4: why it was left

`ToolCall` in `sb-contracts` has `id: String` and an object for `input`. Matching the original needs
`id` optional and `input` any JSON value. `sb-kernel` builds `ToolCall`, and that crate belonged to
a parallel unit. The port's side is `sb-providers`, `openai/mod.rs` (`tool_call_of`,
`parse_tool_arguments`) and `openai/history.rs` (`function_call`).

## Item 7: proof it was closed

`walk` in `sb-log/src/node_fs.rs` asks for a folder once more only (`asked`).
`cargo test -p sb-log --test make_dirs` passes (4 tests, those under `/proc` on Linux only).
The records of W4-REC1 and W2-LAUNCH still describe the old loop.

## Changed outside the named crates

- `sb-contracts`: `ErrorClass::DomException { code }` (item 2); `latest_version` is a JSON value
  (item 8).

## System-specific

- `sb-log/tests/make_dirs.rs`: the `/proc` tests are Linux only.
