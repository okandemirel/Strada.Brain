# W8-AGT2: orchestrator.test.ts lines 5161-10490

- Start: Wed Dec 30 19:52:21 UTC 2026

The case list is `rust/fixtures/sb-agent/W8-AGT2/ported-tests.txt`.

## State found on the base

W5-LRN3, W5-LRN4, W8-KIT1 and W8-AG2 were on the base. W8-AG2 had already ported 89 of the
94 cases; this unit did not write them a second time. The W8-AGT1 branch was merged in first
for the shared support. W8-TSK3 reached the base late; no case in this range builds a
`CommandHandler`.

## Result

| Cases | State |
| --- | --- |
| 89 | ported (88 by W8-AG2 and checked here, 1 by this unit) |
| 1 | TS 6960 (two portal identities), left with W10-WEB1/W10-WEB2: see below. |
| 4 | the `createStreamingProgressTimeout` cases (TS 9880-9960), left as W8-01 (`rust/plan/slim/wave-W8.md`): only the path without a run clock uses it, and no product run takes that path. No unit unblocks them. |

- TS 8149 (W8-AG2 had left it as W8-01) is ported under a run clock. The first-response
  window there is also the call's ceiling, so it is 200 ms instead of 50 ms. With 50/50
  the original, given a run clock, cuts the stream at 50 ms too.
- TS 6960 needs the real WebChannel and monitor bridge. Both are in sb-web, which is not a
  dependency of sb-agent. Its orchestrator side runs with two stand-in clients
  (`ported_ag2_main_events`). The sb-web rows that leave this case are therefore not closed.

No product code changed: neither the check nor the held-out inputs showed a porting error.
No new recording was made (the brief asks for none). The rows earlier units left for this
range are TS 8149 and TS 6960, both named above.

## Files

| File | Lines | Change |
| --- | --- | --- |
| `tests/ported_agt2.rs` | 118 | new, TS 8149 |
| `tests/ag2_main_support/mod.rs` | 1122 | check: see below |
| `tests/ported_ag2_main_plans.rs` | 979 | check: original texts, ids, answer order |
| `tests/ported_ag2_main_paor.rs` | 1253 | check: usage numbers, provider names, extra assertions |
| `tests/ported_ag2_main_events.rs` | 800 | check: rich-input content |
| `tests/ported_ag2_main_credit.rs` | 862 | check: blank-stream usage, one added config removed |

The check had to change W8-AG2's shared support, which the other W8-AGT units also use:

- Streaming stays at its default, as in the original. It is off only where a case keeps the
  log ring (`run_logged`), because the failed stream logs an error the original's mocked
  logger would not keep.
- `Chan` has one-time answers (`answers_once`), and `response_using` sets usage numbers.

## Await points

No product function was added. `ported_agt2` awaits `silent_stream_for_tests` once per
call, as the original awaits `silentStream`; the runtime's virtual time drives its stream.

## Held-out inputs

The checker's own, run on both sides (throwaway scripts, not committed): 813 whole turns,
209 direct calls (172 `silentStream`, 36 trajectory credit, 1 classifier batch) and 496
confirmation runs. No difference in the final comparison (ids and dates normalised).

Not reached: a shell command that raises an interactive confirmation, and how a
`silentStream` fallback that never answers ends (both sides still pending at 500 s).

## Commands run (Linux, Node 26.15.0, `npm ci` under it)

Final tree: `origin/feat/rust-next` at 215fbcb19 merged in, with
`CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --workspace --no-fail-fast`, without `/tmp/test-project` | exit 0; 15671 passed, 0 failed, 13 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | passed |
| on an earlier base: `ported_agt2` and the plans, paor, credit and events binaries with 12 busy loops | all passed |

One run of the workspace tests on the final tree was cut off by the session's one-hour limit
for a background command, with no failure up to there; the rerun above completed.
Not run: macOS.

- End: Thu Dec 31 01:41:55 UTC 2026
