# Port record: W9-CAM4 (campaign manager, part 3)

- Start: Wed Dec 30 14:57:25 UTC 2026

Ported: `src/campaign/campaign-manager.ts` lines 5877-8095 and 8177-8464 into
`sb_campaign::campaign::campaign_manager` (read only; the original is unchanged).

## Files (lines at the time of writing)

| file (under `src/campaign/campaign_manager/`) | lines | what |
|---|---|---|
| `scope_gate.rs` | 923 | scope ledger rows, acceptance checks written, stored and committed, the time box |
| `scope_measure.rs` | 1538 | acceptance batch, measuring, verdicts, repairs, parking, review as a gate |
| `ledger_pass.rs` | 610 | reading, re-reading and completing the requirement ledger |
| `player_runs.rs` | 1143 | built-player runs, coverage, builds, delivery evidence |
| `repo.rs` | 395 | git probes, artifact digest, the milestone commit |
| `fingerprint.rs` | 239 | the tree fingerprint |
| `part3_calls.rs` | 141 | calls into parts not on the base, replaceable in tests |
| `git_run.rs` | 130 | the blocking git calls |
| `evidence_gates.rs` | 100 | verdict against receipt, green after failure, refused proof |
| `assign.rs` | 41 | key order of assigned milestone fields |
| `stubs_cam4.rs` | 18 | `LedgerOutcome`, `projectRevision` |
| `tests_part3.rs` | 2072 | replay and the direct tests |

Fixtures: `rust/fixtures/sb-campaign/W9-CAM4/` (`harness.ts`; `record.ts` into `part3.json`, 100 cases;
`record-held-out.ts` into `held-out.json`, 326 cases; `ported-tests.txt`).

## Changes outside this unit's files

- `sb-acceptance` (lower crate): `StoredCampaign::requirements_json()` added (`campaign_storage/repo.rs`);
  `campaign_storage/codec/merge.rs` writes `scopeVerdict` whole, as the original assigns it (without this a
  red verdict after a green one stored `state` as the last key).
- `sb-acceptance` also gained `order_ladder_keys`, and `order_milestone_keys` finds the earlier
  milestone by id, not by position (W9-CAM2's `revive_scheduler.rs` calls it too).
- `sb-campaign` W9-CAM2 files: `parts.rs` `project_revision` is async (and its fake in `tests_manager.rs`,
  the call in `commands.rs`); `scope_service.rs` `ScopeChecks.unbound` is an ordered list of
  `(String, JsString)`; `tests_manager.rs` `mulberry32` and `set_task` are `pub(super)`; `mod.rs` module lines.
- `sb-campaign/Cargo.toml`: `sb-codeintel`, `sb-proc`, `sb-workspace`.
- `sb-workspace/tests/tree_change_index_tripwire.rs`: `UNROUTED` gained
  `repo.rs#commit_milestone_work`, with the original's reason: it stages and commits what is already in the
  tree and changes no file in it. `commit_acceptance` takes the write lock inline and names the code-index
  point as the original does.

## Left out, with the proof run again

- [W9-08] one implementation of the built-player round loop. Lines 7796-7908 and 7915-7984 name the same
  calls in the same order: clear, underTicket, refusedProof, readPlaythroughVerdict,
  verdictDisagreesWithReceipt, artifactIsForeign, greenVerdictAfterFailure, rememberVerifiedSessions,
  nextPrimaryBatch, withRememberedWorstPerf, trim. The second copy's differences (how a refusal is returned,
  wording, the warning) are kept.
- [W9-12] the blocking probes `projectIsDirty` (6899), `projectRepoState` (6943), `projectRevision` (7146);
  the kept copies are 7111-7139. `treeForClosure` and `pastAcceptanceCommits` wait for the answer. A closed
  manager answers the kept probes `""`, dirty and unknown.
- [W6-22] the writes of `acceptanceFile` (6189) and `timeBoxSplitFrom` (6806). `grep` over `src`,
  `web-portal/src` and `scripts` finds the declarations (`types.ts` 358, 372), those two assignments and one
  test assertion (`scope-settle-manager.test.ts:1272`); no product code reads either. The recorder deletes
  both from the original's stored ladder.

## Await points

Every `async fn` below awaits where the original does; a function not listed awaits nothing.

- `ensure_ledger`: `complete_ledger_pass` (started).
- `complete_ledger_pass_after_submit`: the pass (started), `tell` after a failed pass, `tell` at the end.
- `complete_ledger_pass`: `completeLedgerByModel` (started), each planner call inside it.
- `ensure_acceptance`: `write_missing_checks`, then `commit_acceptance` (both started).
- `write_missing_checks`: the author call, then the store (a ready future, as `await storeChecks`).
- `commit_acceptance`: one yield, the write lock, the git calls.
- `past_acceptance_commits`: `projectRevisionAsync` (started).
- `acceptance_batch`: the ticket, the suite runner, the admission; `acceptance_gate_deps`' revision waits
  for `treeForClosure`.
- `measure_scope` / `measure_scope_once`: `measureAcceptance` (started), `treeForClosure`,
  `repair_checks`, and itself once more after a repair.
- `repair_checks`: each author call, the store, `commit_acceptance`.
- `apply_scope_verdict`: `park_milestone`, `submitCurrentMilestone`, `onMilestoneOutcome`.
- `park_milestone`: `tell`.
- `review_as_gate`: the independent review (started).
- `attach_delivery_evidence`: the sending (started).
- `measure_build`: each target's ticketed build.
- `measure_player_run`, `player_rounds`, `measure_other`: the ticket and the runner, round by round.
- `project_revision_async`, `project_is_dirty_async`, `project_repo_state_async`, `exec_git`, `probe_git`:
  the git child; `project_repo_state_async` starts the revision probe first.
- `digest_artifact`: the digest (started).
- `commit_milestone_work`: one yield, the write lock, the commit.
- `tree_for_closure`, `under_ticket`, `review_outcome` (`part3_calls.rs`): the call they stand for.

## How it is proven

`part3.json` was recorded from the original with Node 26.15.0: scope verdicts over red, green and not
measured (flaky, skipped, harness faults, compile errors, disputes, outage), rows and files written, ledger
reads and passes, builds, player runs, tree fingerprints, git commits, and git's argument lists with a
CRLF `status` (through a recording git first on `PATH`). The original agreed with itself when recorded again
under load.

Compared without key order: `buildVerdict`, `playerPlaythrough` and `playerRunsByTarget`. The order there
is that of `sb-acceptance`'s codec (`RECORD-W6-ACC2.md`: a fixed field order cannot reproduce the
original's, which depends on the path). Their values are compared exactly.

Cases the recorder cannot pin (file stamps, a FIFO, the lock) are direct tests in `tests_part3.rs`.

Commands, all from `rust/` except the last, with Node 26.15.0 first on `PATH`:

    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test --no-fail-fast        (CARGO_INCREMENTAL=0, debug info off: the disk is small)
    npx vitest run src/tests/provider-key-literals.test.ts

All four passed on the branch with `origin/feat/rust-next` at `e53f43547` merged in: 15028 tests passed,
0 failed, 13 ignored.

Under a load of about 50 on 4 cores, both recordings came out byte for byte the same as the committed
files, and `cargo test -p sb-campaign` passed.

## Independent check

A second agent compared 326 held-out cases, log lines and git's argument lists included, and read both
sides. It found five differences, each repaired with a case that failed before:

- the order of newly gained keys on milestones after the first (a time-box split);
- one milestone's assignment reserving key places in the others;
- a failed first build reserving a place for `projectBuildTarget`;
- the commit note and a split row's text replacing half a character where the original keeps it.

It also removed a compile-detail fallback that could never apply.

## Differences and edges

- `x = undefined` keeps a key slot in the original; only keys actually assigned get one here.
- `campaign.requirements !== ledger` (identity) is compared by value.
- A negative or fractional `currentMilestone` at the time a split is inserted has no case.
- The exact order of awaits through the ticket stand-ins has no case.
- The stored sources' `writtenAtMs` is read with one more `list_acceptance`.

## What waits

- Windows: the git probes and the commit on a Windows machine (only CRLF and Windows spelling of `status`
  output were scripted on Linux).
- macOS: the tests have run on Linux only.
- The stubs of W9-CAM3 and W9-CAM5 that this unit calls; whoever merges second removes duplicate stubs.
- End: Wed Dec 30 21:05:13 UTC 2026
