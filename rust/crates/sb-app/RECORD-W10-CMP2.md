# Port record: W10-CMP2 (both daemons on everything that waits for a clock)

- Start: Fri Jan  1 15:42:22 UTC 2027

## What there is

`tests/w10_cmp2_shadow.rs` runs the scripts of `tests/w10_cmp2/` on both daemons: the original's
`src/index.ts` under Node 26.15.0 and the port (the test binary, which is then the daemon). Both
start at the same invented time and the script moves their clock. It reuses the place, sink,
fakes and normalisation of W10-CMP1 (`tests/w10_cmp1/{world,script,normal,expected}.rs`,
unchanged).

After every step it records: lines of `strada-brain.log`, provider requests, web frames, rows
gone and new in every database, and the calls of the fake programs. At the end: exit, files,
databases and logs, as W10-CMP1 compares them. Those write every time as one mark; the times
themselves (new rows, log, requests, frames) are kept beside them as seconds after the start and
must agree to 120 s (`tests/w10_cmp2/times.rs`).

Modes: by default the port is compared with the recorded original
(`fixtures/sb-app/W10-CMP2/<scenario>.json.zst`). `SB_CMP2_LIVE=1` runs the original too.
`SB_CMP2_SELF=1` compares the original with itself, nothing expected. `SB_CMP2_RECORD=1` does the
same and writes the fixture only when the two runs agree; then run `sb-replay/node/pack.mjs` and
`escape-keys.ts`. `SB_CMP2_REPORT=<prefix>` writes the differences and both sides' sections.
The recorder is this test binary, not `record.mjs`: one script drives both sides.

## The clock

The clock starts at `SB_CLOCK_START` and runs at the real rate. The test jumps it forward through
the file `SB_CLOCK_FILE` and waits for `<file>.ack`. A jump is what a machine that slept sees:
wall clock and timers move, each due timer fires once. A held clock was not used: both daemons
sleep on timers while they boot, and would not come up.

- Original: `tests/w10_cmp2/clock.mjs`, preloaded with `--import`. It keeps Node's lists, so that
  late timers fire in Node's order, and moves `AbortSignal.timeout`. Not moved: the `timeout` of
  `child_process`, which Node arms inside itself.
- Port: `tests/w10_cmp2/daemon.rs` calls `sb_rt::move_clock` (`test-hooks` only).

## Changes to lower crates (additive)

| crate | change |
|---|---|
| `sb-js` | `test_clock` (new); feature `test-hooks` |
| `sb-rt` | timers and `date_now` read `test_clock`; `move_clock` (`test-hooks` only) |
| `sb-log`, `sb-contracts`, `sb-values`, `sb-config`, `sb-proc`, `sb-sqlite`, `sb-backup` | their own reading of the system clock goes through `sb_js::test_clock::wall`, which gives it back unchanged without `test-hooks` |

Two porting errors of the product were found by leaps of the clock, and repaired:

- `sb-net` (`net/fetch.rs`, which RECORD-F1-DIFF speaks of): the limits of a request (headers, body, connect) were ordinary timers. undici counts
  ticks of its own (`fast_timer.rs`), so a leap does not use them up. Scenario `held`, and the
  test in that file.
- `sb-app` (unit W10-BOOT3), `status_provider`: the promise the original's arrow function returns is taken up a
  tick later; the build status was sent before the cancelled task. Scenario `revival`, last step.

One difference came from the hook itself: `sb-log`
read the system clock, so after a jump the port's log entries were older than the task that wrote
them and the verifier ignored them. That is the reason for the last row above.

## Scripts

| scenario | what fires | restart variant |
|---|---|---|
| `timers` | approval expiry (queue), consolidation, cron trigger, digest, update check against the fake `npm`, then a jump over two days | `timers_restarted` |
| `gate` | a campaign's approval gate (72 h) | `gate_restarted` |
| `revival` | campaign self-revival, then the time box of its sprint | `revival_restarted` |
| `budget` | wait for the daily budget window | `budget_restarted` |
| `retry` | automatic retry of a task whose provider fails | `retry_restarted` |
| `resume` | rolling checkpoint, then the resume sweep after a restart and the resumed run | (is one) |
| `held` | the limit of a provider request that is not answered | |

All but the last two have a `_far` variant: one leap of nine days right after the arming. Each
of the others has a step before the time, in which the original fires nothing, and one after it. `told`
moves the port's gate by ten minutes and requires the difference to be reported, in what fired and
in the stored time. `orders` compares the clocks themselves: the order of late timers in Node
(its loop kept busy), in Node under `clock.mjs` and in the port under `move_clock`.

## What differs and stays

Listed in `tests/w10_cmp1/expected.rs` and `expectations()` in `tests/w10_cmp2/scenarios.rs`, one
line each: the omissions of W4-RET1, W4-REC1, W4-05, W5-LRN1 and W5-MEM1, each proved in that
unit's record, and the launcher's lines (the original is started without it).

## What is compared less strictly (`measured()`, `sections()`)

Every rule names its place. Those for values that differ between two runs of the original:

- what is left of a wait: `backoffMs`, `waitingOutProviderCooldownMs`, `waitMs` and the same in
  its message to 10 s; `storedInMs` to five minutes;
- `elapsed`, `duration`, "Time since last mutation", `importanceScore` (3 places);
- the hash of a random token in which a rule of W10-CMP1 found a time;
- random or timed names: goals, `hist_decision_`/`hist_milestone_`, tool and decomposition
  failure files, the owner's number, process ids;
- segments of a text index, and the keys (not the bytes) of `embedding-cache.bin`;
- the lines of the model catalogue's refresh, which are detached from the step that woke it;
- `identity_state.total_tasks` in the per-step rows of `resume` only: a timer writes it at the moment the
  resumed run ends. The rows at the end compare it exactly.

Those that let a recording be replayed elsewhere: host name, the sink's port, the hash in a
vault's id (it hashes the folder), a folder cut short by a summary, the folder names in `projectWorldFingerprint`, the character counts of a prompt that names the folder (`baseChars`, `contextLayersChars`, `totalChars`, `promptChars`, `turnContextChars`, two memory sections; the prompt itself is compared in the requests), `content-length` (the body is
compared). And W4-RET1: `avgSimilarity` and one score to 5 places (double here, float there).

## Await points

`status_provider` has the original's two more (above). `sb_rt`'s drive loop has the same await points; the alarm it sets is
`unmoved(at)`, which is `at` without `test-hooks`.

## Platforms

Recorded on Linux. Waiting: the replay and the live comparison on macOS (the cut folder in one
summary depends on the length of the temporary folder's path), and on Windows, where the test does
nothing. Git here is older than 2.44: `xtask --test fix_guarded_rewrite_test` and 3 cases of
`fix-guarded.test.ts` fail for that.
