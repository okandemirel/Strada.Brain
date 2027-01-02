# W10-WEBT1: port record

- Start: Wed Dec 30 22:10:17 UTC 2026

## What the unit did

W10-WEB1 and W10-WEB2 had already ported most cases of the six web channel test files.
This unit checked that every case has a counterpart that asserts what the original asserts
(all 173 names of `npx vitest list`), and ported what was left. The porter changed no
product code; the check below repaired one line. W10-WEB3 was merged from its branch and is unchanged.

`rust/fixtures/sb-web/W10-WEBT1/ported-tests.txt` lists every case: 171 ported, 2 left.

## Files (lines)

| File | Lines |
|---|---|
| `tests/w10_webt1_owner_budget_test.rs` | 269 |
| `tests/w10_webt1_supervisor_run_test.rs` | 244 |
| `tests/w10_webt1_proxy_dashboard_test.rs` | 215 |
| `tests/w10_webt1_support/relay.rs` | 58 |
| `tests/w10_webt1_support/recorded.rs` | 31 |
| `fixtures/sb-web/W10-WEBT1/record.ts`, `cases.json`, `ported-tests.txt` | 246, 869, 181 |
| `tests/w10_webt1_held_out.rs` | 841 |
| `tests/w10_webt1_verify_env_test.rs` | 152 |
| `fixtures/sb-web/W10-WEBT1/record-held-out.ts`, `held-out.json` | 593, 115 |

`Cargo.toml`: one dev-dependency, `sb-tasks`. No lower crate changed.

## Closed cases

- The supervisor run (left by W10-WEB1, W10-WEB2, W8-SUP1).
- The guest's plain-language budget change (left by W10-WEB1, W8-TSK3).
- The proxy-trusted-origin file, now against the real `DashboardServer` (W10-WEB1 used a
  stand-in and left the direct-to-dashboard case).

`record.ts` runs the same three scenarios on the original (command at its head); the Rust
tests compare frame for frame, text for text, and status and body with `cases.json`. It
listens on loopback, so it is not run through `record.mjs`, which refuses listening. Nothing
in it depends on the platform.

## Independent check

`fixtures/sb-web/W10-WEBT1/record-held-out.ts` records the original on inputs the porter did
not choose, `held-out.json` holds inputs and answers, and `tests/w10_webt1_held_out.rs` runs
the port on them: 6 supervisor runs, 21 budget sentences, 73 requests, and a client that comes
back to a full board after a text and a stream it missed. `tests/w10_webt1_verify_env_test.rs`
compares the variables a verify check hands to npm, for 57 names with two values.

One porting error was found and repaired: `verify_runner.rs` folded the case of every letter of
a variable's name, the original only that of ASCII letters. The variables test fails without
the repair. Nothing else differed.

Masked in both: numbers under a time's name, the milliseconds after `elapsed=`, and the random
stream and message ids of the returning client. Of the HTTP headers, `date`, `connection`,
`keep-alive`, `transfer-encoding` and `content-length` are not compared.

Single changes to the channel's code were tried against the web tests. Three were noticed by
no test (which frame leaves a full board, board before missed messages, a whole stream text
after a failed send); the returning client's test fails on each.

## Left out, with the proof

- `canvas:save`: slim entry W10-11, applied by W10-WEB1.
  `grep -rn "canvas:save" web-portal/src` finds no sender.
- `npm.cmd` on Windows: `sb-web` is unix-only, on every platform this runs on.

## Await points

Only test code has `async` functions.

- `owner_budget`: `until` (a timer per turn); the test body: two `connect_profile`, the two
  `until`, `sync`, `disconnect`.
- `supervisor_run`: the test body: two `connect_profile`, `sync`, `execute`, `close_socket`,
  a third `connect_profile`, `disconnect`.
- `proxy_dashboard`: `Portal::start` (`connect`, `listen`), `Portal::stop` (`disconnect`,
  `stop`), `mutation` (`http`), and each test (start, request, stop).
- `held_out`: the same as the three above, plus the returning client's `send_text`,
  `start_streaming_message`, `update_streaming_message` and `handshake`, and one 50 ms
  `sleep` per budget sentence after all expected was seen.
- `verify_env`: `Ws::open`, `wait_messages`, `until`.

## Gates (Linux, Node 26.15.0)

Base: the `feat/rust-next` merged in `97d414b3`, with W10-WEB3, which was not yet on it, from
its branch as merged in `7326bb08`.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0 4` to `3 4`: 4082, 3480, 4199 and 3826 tests passed. In part 2 one
  program, `sb-goals` `decomposition_failure_archive_test`, failed twice: it expects no `/x`
  on the machine, and a mistyped command of this session had left an empty one. With the file
  removed its 4 tests pass.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- Both recording scripts, played again at a load above 30, wrote the committed files byte for
  byte.
