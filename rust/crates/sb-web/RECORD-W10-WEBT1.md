# W10-WEBT1: port record

- Start: Wed Dec 30 22:10:17 UTC 2026

## What the unit did

W10-WEB1 and W10-WEB2 had already ported most cases of the six web channel test files.
This unit checked that every case has a counterpart that asserts what the original asserts
(all 173 names of `npx vitest list`), and ported what was left. No product code changed; no
porting error was found. W10-WEB3 was merged from its branch and is unchanged.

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
