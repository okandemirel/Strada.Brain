# sb-campaign port record, W9-CAMT4

- Start: Thu Dec 31 00:05:50 UTC 2026

The other whole-manager campaign test files. They drive the manager as ported by W9-CAM1..5; all
of them are under `src/campaign/campaign_manager/tests_camt4/`, one module per original file, with
the fake task manager, planner and messenger in `mod.rs`. They live inside the crate because the
originals reach private members. Every case and where it runs:
`fixtures/sb-campaign/W9-CAMT4/ported-tests.txt` (200 cases, none left).

## Files

| Original (`src/campaign/`) | Port (`tests_camt4/`) | Lines |
|---|---|---|
| (shared drivers of the files below) | mod.rs | 566 |
| acceptance-in-prompt.test.ts | acceptance_in_prompt.rs | 542 |
| campaign-attached-design-gate.test.ts | attached_design.rs | 168 |
| campaign-budget-wait.test.ts | budget_wait.rs | 139 |
| campaign-design-doc.test.ts | design_doc.rs | 72 |
| campaign-fingerprint-coarse-clock.test.ts | coarse_clock.rs | 188 |
| campaign-ledger-lifecycle.test.ts | ledger_lifecycle.rs | 1651 |
| campaign-manager-dispose.test.ts | dispose.rs | 94 |
| campaign-reconnect.test.ts | reconnect.rs | 264 |
| campaign-repository-probes.test.ts | repository_probes.rs | 117 |
| campaign-revive-words.test.ts | revive_words.rs | 65 |
| campaign-unattended-question.test.ts | unattended_question.rs | 61 |
| compile-gate.test.ts | compile_gate.rs | 151 |
| delivery-entry-point.test.ts | entry_point.rs | 62 |
| gdd-discovery.test.ts | gdd_discovery.rs | 114 |
| ledger-closure.test.ts | ledger_closure.rs | 749 |
| prose-only.test.ts | prose_only.rs | 198 |
| review-gate.test.ts | review_gate.rs | 741 |
| structure-in-prompt.test.ts | structure_in_prompt.rs | 212 |

`art-gap-vocabulary`, `outage-settle` and `campaign-manager-scope-wiring` were already compared
with the original by W9-CAM2 and are not written again.

## Changes outside the tests

The ported cases showed no porting error. Test-only seams (`#[cfg(test)]`, nothing in the product
build) stand for the original's mocks and spies:

- `campaign_manager/fingerprint.rs`: `PINNED_STAMPS` (the coarse clock) and `OPENED`.
- `campaign_manager/ledger_pass.rs`: `READ_FAULT`, `PASS_FAULT`.
- The measured structure block is given through `probes.structure`, a seam W9-CAMT1/3 brought.
- `Cargo.toml`: dev-dependency `sb-turn` (the message router's `ChatWork`).

## Where the port's test differs from the original

- Dispose during a digest: no file-system mock exists, so a 32 MiB file read a piece a turn is the
  slow disk. A digest left alone counts the turns of a whole read; `dispose` comes a quarter of
  the way in, and the digest must end within another quarter. That stands for the read count and
  the 1.5 s bound.
- Repository probes: the port has the async probes only. git's processes are counted by a recording
  `git` first on `PATH`, in a child of the test binary.
- Revive words: a stored failed campaign stands where the original stubs `findLatestRevivable`.
- Ledger closure, unreadable ledger: `requirements_unreadable` is set on the loaded campaign, since
  a save drops the derived flag. "No gate wired" runs as gate off, the port's default.
- Review gate: the real store and a `Cam4Parts` stand-in; a damaged column is written with SQL.
  The shadow case cannot observe the resolver being asked `[[]]`; it asserts
  that nothing is open and that no audit failed, which the planner there would answer to a question.
- Prose only, dirty tree: on `project_is_dirty_async`.

## Left: one difference found by the check, not repaired

A stored ledger row whose `lastResult.outcome` is none of the six words of the original's
`RowOutcome` (the check tried `inconclusive` and `error`). The original's `isReadableLedger` does not
look at the outcome, and `acceptance-prompt.ts:163`, `campaign-manager.ts:8610` and
`scope-report.ts:281` print the stored word. The port's `decode_result`
(`sb-acceptance/src/campaign/campaign_storage/codec/ledger.rs`) reads it as `unmeasured` and shows
that. Only a hand-edited database holds such a word. Keeping it needs another shape for
`RowResult` or `RowOutcome` in a lower crate, which is not an additive change.

## Recordings

None: every expected value is the one the original test states.

## Await points

No product function was added or changed. The tests await where the originals do; `vi.waitFor` is
`wait_for` (a state, up to 60 s) and `vi.advanceTimersByTimeAsync` is `advance` on `sb_rt`'s
virtual time.

## Independent check

A second writer compared the tests with the 21 originals and ran inputs of its own through both
sides: 228 scenarios, without a difference except the one under "Left", whose inputs were then
taken out. Its scripts and Rust driver are not committed, so nothing here reproduces those runs.
Two cases were strengthened (the dispose digest is cut in mid-read, the ownership-ledger case of
`prose-only` now runs here). After it, the shared fake's `retry_task` was made to submit a child
task as `campaign-budget-wait.test.ts`'s fake does; it had answered nothing.

## Gates

Linux, Node 26.15.0, on `feat/rust-next` at 159d8ccc merged in (it holds W9-CAM3, whose branch
tip e90005d1 is in it): `python3 ci/shard.py 0..3 4` all
pass, `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` clean,
`src/tests/provider-key-literals.test.ts` passes. The unit's tests also passed repeatedly under a
load average of 19 to 52 on 4 cores (on the base before the later merges). Not run on macOS.

### Repaired after merging the base

- First merge (f89ce76c): `tests/replay_modules.rs` conflicted between the new
  `Task::estimated_cost_usd` and the W9-CAM3 signature of `find_latest_lineage_task`;
  `tests_camt4/{mod,ledger_lifecycle}.rs` took the new field.
- Second merge (159d8ccc): the base had repaired the two `sb-tasks` mocks itself, and its version
  is kept; its `probes.structure` seam replaces this unit's own for the structure block.

After the last change (the fake's `retry_task`, a test file only): fmt, the workspace's clippy and
`cargo test -p sb-campaign` pass; the four parts were not run again.

- End: Thu Dec 31 04:48:18 UTC 2026
