- Start: Sat Jan  2 11:47:19 UTC 2027

# W12-MAC1: macOS, the open items

## The items

| Id | How it ended | What proves it |
|----|--------------|----------------|
| F508.4 | PENDING | kill sweep and soak on macOS |
| M3.1 | already closed | CI run 53287569296 (`71ef97b10`): `golden_run_heldout` 9 passed, `a_chain_whose_every_key_is_refused` among them |
| W10-CLI1.7 | already closed | same run: `w10_cli1_replay` 1, `w10_cli1_heldout` 1, `w10_cli1_ported` 94, `w10_cli1_sigint` 1, none failed |
| W10-SET1.2 | already closed | same run: `w10_set1_doctor_replay`, `w10_set1_wizard_replay`, `w10_set1_status_replay` and the other `w10_set1_*` green |
| W10-SET2.3 | repaired, test added | `w10_set2_replay` 47 green in the same run. The real terminal showed a porting error (no line editing): repaired, `w12_mac1_tty`, 21 cases, recorded from the original and replayed on macOS (run 53303415226). Browser: run 53297452409, `setup --web` of both engines was connected by Safari and ended on Ctrl+C |
| W6-ACC3.7 | test added | same CI run: `sb-acceptance` and `sb-agent` green. The one case group left out, gated to Linux, now runs on every Unix: 6 passed on macOS (run 53303415226) |
| W11-GATE3.4 | already closed | job 165053876552: `cargo test -p xtask` and `cargo xtask checks` green |
| M6.1 | repaired | job 165127551865, Chromium headless shell on macOS: the port beside the recording (with `live.macos.json`) 2 passed, and beside the original run on the same machine 2 passed (the second also green in run 53301152254) |
| F102.1 | repaired | the same job: driver `playwright-core` 1.65.2 on the port, 1.60.0 in the original. On macOS the two screenshot sizes are the only cases unlike the Linux recording |
| M15.2 | already closed (checked) | job 165053876552: `npm pack`, `npm install -g`, native program placed by the package's own installer from a local server; no quarantine attribute, linker signature, `STRADA_ENGINE=rust strada --version` answers, also with `dist/index.js` moved away |

M15.2: no GitHub release exists yet (the download by npm's own postinstall answered 404), so the
download was made from a loopback server with the archive built in the job.

## Differences found and repaired

- **Terminal (sb-channels, sb-app).** At a terminal the original reads through Node's `readline`: cursor
  keys, history, kill and yank, redraw on resize, what Ctrl+C, Ctrl+D and Ctrl+Z do. The port left the
  line to the system's line discipline. Ported in `channels/cli/line_editor.rs`, `tty.rs`, `width.rs`;
  Unix only. The independent check compared random key sequences with Node 26.15.0 and repaired the
  rest. Tests: `the_keys_of_the_recording_draw_what_readline_draws`,
  `every_character_is_as_wide_as_node_says`, `w12_mac1_tty`.
- **The live comparison itself (test only).** The tool allows 60 calls a minute; the port was quick
  enough on macOS to reach the limit, so `live.ts` and `live.rs` now pace their calls.
- **Call log colour (sb-browser).** The original colours the browser call log as the `colors` package
  decides (`CI`, `TERM`, `COLORTERM`, `TERM_PROGRAM`, `TEAMCITY_VERSION`, `FORCE_COLOR`); the port
  looked at `FORCE_COLOR` only. Recorded in `fixtures/sb-app/W12-MAC1/colors.json` (60 environments),
  test `colours_are_on_where_the_original_has_them_on`.

## What the system decides

- `fixtures/sb-app/W12-MAC1/tty.macos.json`: one case, the program that opens the browser (`open`).
- `fixtures/sb-browser/W6-BRW/live.macos.json`: two cases, the byte size of a screenshot.
- `store_sync.rs`, `a_refused_removal_is_worded_by_rm`, stays Linux only: it states Linux's wording
  for error numbers that cannot be provoked in a recording.

## Differences left

- `strada assets-local-setup` (Apple Silicon) asks "Pick 1-N" with the plain line reader of `sb-unity`:
  no line editing there; by reading the code, Ctrl+C ends it by signal.
- Invalid UTF-8 at the end of a read (overlong or surrogate bytes) shows its replacement character one
  read earlier than Node.
- A pasted U+009B is counted differently, so the cursor can stand one cell off.
- Windows still has no line editing at the terminal.

## Gates on Linux

Base tested: `origin/feat/rust-next` at `ba4385169`, merged into this branch. `cargo fmt --check` and
`cargo clippy --workspace --all-targets -- -D warnings` clean; `provider-key-literals.test.ts` 4
passed; shards 2 and 3 green. Failures, none from this unit:

- `xtask --test fix_guarded_rewrite_test`: this machine's git is older than 2.44 (known).
- `w10_back1` (`rows.rs:293`) and `w10_cmp2_shadow` (`scenarios.rs:430`, "timers: 212 differences"):
  both fail the same way on a clean checkout of `ba4385169` without this branch.

After those runs only `sb-browser/tests/live.rs` (an ignored live test) and this record changed.
