# Port record: W10-WEBT3, dashboard server, settings, personality and operator-token tests

- Start: Wed Dec 30 22:11:39 UTC 2026

W10-WEB3, merged into this branch at the start, had already ported every case of the five test
files. This unit checked those tests against the originals, added what was missing and made a
recording of its own. No product code changed.

## Files

| File | Lines | What |
|---|---|---|
| crates/sb-web/tests/w10_webt3_budget_write_test.rs | 129 | the config write that fails |
| crates/sb-web/tests/w10_webt3_held_out.rs | 779 | replay of the held-out recording |
| fixtures/sb-web/W10-WEBT3/held-out-cases.ts | 225 | the independent check's inputs |
| fixtures/sb-web/W10-WEBT3/record-held-out.ts | 343 | records the original |
| fixtures/sb-web/W10-WEBT3/held-out.json | 1 | the recording: 21 servers, 1,016 steps |
| fixtures/sb-web/W10-WEBT3/ported-tests.txt | 225 | every original case and the test that holds it |

## Original cases

`mutation-coverage` 7 (51 as run), `server-personality-routes` 32, `server-settings-routes` 49
(56 as run), `server.operator-token` 25, `server` 54. All ported, none left, no other unit's
list had one of these as left.

One case was weaker than its original: "maps an updateConfig failure to 400" failed the read of
the config after an empty update. `w10_webt3_budget_write_test.rs` fails the update itself.
The budget answer of "merges the snapshot with the config" is checked in part there and in
whole by `W10-WEB3/held-out.json`.

No new recording was needed for a case. The held-out recording is the independent check's; it
listens on loopback, so it does not run through `record.mjs`.

The eight servers named `credential …` (13 to 20: `fresh`, `stale`, `directory`, `below a file`,
`none`, `fresh `, `freshremoved`, `freshsame`) hold the system's own error texts (`EADDRINUSE`,
`EISDIR`, `ENOTDIR`). They are replayed by a test of their own,
`the_credential_file_servers_answer_as_recorded_with_the_systems_error_texts`. Recorded on Linux,
not yet run on macOS. `load_here` reads the `record.mjs` case format, which this recording is not.

## Await points

No async function was added to the product.

| Test function or task | Awaits, in order |
|---|---|
| budget write case | the request |
| held-out replay | server `start` and `stop`; a 1 ms poll while the client thread works; a 5 ms poll until the credential file is gone and the port is closed; the stop task |

## Gates

On Linux with Node 26.15.0: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
the four test parts of `ci/shard.py` (4075, 3502, 3919 and 4070 passed, none failed) and
`provider-key-literals` passed. The held-out recording, made again under load, is the committed one.
Base: `feat/rust-next` at f9d40ec3, with W10-WEB3 from `claude/dashboard-server-rust-port-3ua5o3`
at 41b38c1e. Not run on macOS.
`feat/rust-next` moved while the tests ran; it merges into this branch without a conflict and was
not tested with it.

- End: Wed Dec 30 23:59:37 UTC 2026
