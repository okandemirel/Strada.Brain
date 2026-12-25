# Port record: W4-WS2 (lease manager)

- Start: Fri Dec 25 15:46:33 UTC 2026

## Files and line counts

| Original (src/) | lines | Port (rust/crates/sb-workspace/src/) | lines |
| --- | ---: | --- | ---: |
| agents/multi/workspace-lease-manager.ts | 2390 | agents/multi/workspace_lease_manager/ (15 files), cp_sync.rs | 4243 |
| agents/multi/lease-seed-sync.ts | 240 | agents/multi/lease_seed_sync.rs | 340 |
| agents/multi/lease-seed-recovery.ts | 78 | agents/multi/lease_seed_recovery.rs | 170 |
| core/bootstrap-stages/workspace-lease-setup.ts | 67 | core/bootstrap_stages/workspace_lease_setup.rs | 71 |

One lower crate gained a field: `CapturesPruned::unmarked` in sb-contracts, which the original's object
carries at run time though its declared type does not name it. No Cargo.toml changed. lib.rs gained
`pub mod core;`. src/ and scripts/ are unchanged.
The crate is not wired into the binary.

## Left out, with the proof

- `getActiveLeaseCount`: `grep -rnw getActiveLeaseCount src scripts` finds its definition and two
  lines of workspace-shutdown-commit.test.ts (97, 118). Both cases also exercise dispose, so they are
  ported and read a test-only `active_lease_count()`.
- The request field `preferGitWorktree`: only tests pass it. The manager option of that name stays.
- No test case was dropped.

## Differences of form

- `cpSync` with a filter is ported as cp_sync.rs. Its texts were taken from Node 26.15.0; the two for
  a socket and a FIFO were not recorded.
- `isAlreadyGone(err)` takes the error's code. `new_in(options, env)` takes the environment the
  constructor reads.
- `lease_handle` holds the lease object that acquireLease builds; `commit::deletions` holds the
  deletion pass of commitLease. Neither adds an await.
- `await import(...)` before the project lock is one `yield_now`.
- `utimes` from `mtimeMs` follows Node: whole milliseconds, no rounding to microseconds.
- Test-only hooks, all behind `cfg(any(test, feature = "test-hooks"))`: a coarse file clock, a stand-in
  for the salvage, a step after a copy, forgetting salvaged roots, the active lease count, file calls that refuse (`fsx::faults`).

## Await points

Compared by reading, function by function. "Points" are the original's awaits in source order. A
Rust `.await` on a plain future adds no turn and is not one. Where the original has a closure, the
port has a method of the named module; the order inside each is the original's.

| Original function: its awaits in order | Port |
| --- | --- |
| mapWithConcurrency: worker, Promise.all (2) | seeding::map_with_concurrency |
| pathExists: access; sameContent: Promise.all (1 + 1) | commit::decide path_exists, same_content |
| salvageOrphanedLeases: recoverSeed, commitLease (either of 2), preserveCommits, indexChangedFiles, runner (6) | salvage::salvage_orphaned_leases |
| constructor's salvage chain: the catch and finally turns | manager::start_salvage |
| acquireLease: barrier, canUseGitWorktree, snapshot, createGitWorktree, removeGitWorktree, createTempCopy (2 sites), 2 snapshots, seededRevision, readLeaseBaseline, waitForSeedTick, commitLease, indexPublishedFiles, releaseImpl (15) | manager::acquire_lease, lease_handle commit, release_lease |
| dispose: allSettled, commit, release (3) | manager::dispose, dispose_lease |
| canUseGitWorktree: runner (1) | seeding::worktree::can_use_git_worktree |
| createGitWorktree: runner, readHead, initSubmodules, syncUncommittedState, discardWorktree (5); initSubmodules: runner (1) | seeding::worktree |
| replayLeaseCommits: stat, listLeaseCommits, leaseHoldsOnlyItsOwn, replaySubmoduleCommits, readCommitDiffs, hashLeasePaths, git calls, replaySubmoduleCommits (17) | replay::replay_lease_commits, refresh_index |
| preserveCommits (1), removeGitWorktree (2), discardWorktree (1) | commit::write |
| commitLease, the refusals and the lock: switchedLeaseRefusal, import, acquire | commit::decide not_run |
| commitLease, walk: readdir, walk; quarantine: mkdir, copyFile | commit::decide walk, quarantine |
| commitLease, processFile: stat, the pathExists/sameContent/quarantine pairs, 2 readFile, stat, seedHeadVerdict, hashFile, quarantine | commit::decide decide, already_there, refuse, user_changed, process_file |
| commitLease, decide and write: walk, map, quarantine, staging, rename, rollback, rm, rmdir | commit::decide publish, commit::write write_phase and its methods |
| commitLease, deletions: map, pathExists twice, mkdir, copyFile, stat, hashFile, reason, unchangedSinceSeed, preserve, rm, copyFile | commit::deletions |
| commitLease, the end: replayLeaseCommits, hashFile, stat | commit::decide publish, deleted_change |
| createTempCopy: readHead, mkdir, copyTree (3) | seeding::temp_copy create_temp_copy |
| copyTree: stat or lstat, mkdir, readdir, map, copyTree, readlink, rm, symlink, copyFile, utimes | seeding::temp_copy copy_tree |
| snapshotMtimes: readdir, map, walk, stat, hashFile, walk (6) | seed_snapshot walk, visit, snapshot_mtimes |
| waitForSeedTick: writeFile, stat, sleep, rm (4) | seed_snapshot wait_for_seed_tick, read_clock |
| inCheckout: run (1); syncUncommittedState: run, cloneWithoutFiles, inCheckout, 2 git (5); cloneWithoutFiles: 2 inCheckout | lease_seed_sync |
| recoverSeed: readHeadLog, pathsTheProjectChanged (2); pathsTheProjectChanged: listSubmodulePaths, 2 git, seedHeadVerdict (4) | lease_seed_recovery |

## Recorded and replayed

fixtures/sb-workspace/W4-WS2/record.ts, run with Node 26.15.0, makes lease scenarios on real git
repositories (submodules, a crashed owner, commit after commit, commit after release, a stopped
runner) and the exported stamp rules. Compared per step: the result or error text, the commands in
order, the log, and the files. Ids, object names and times are masked.

- cases.json: 295 cases, all equal. heldout.json: 295 cases of another seed, recorded after the port
  matched, all equal.
- In heldout case lease-70 the original checks two files at once and the order of their commands
  varies from run to run; the fixture holds the order of three later runs.
- ported-tests.txt: every case of the 14 test files, the two cases W4-WS1 left for this unit, and 71
  of the 73 cases of workspace-lease-commit.test.ts and workspace-lease-switched.test.ts.

## Independent review

By a checker that did not write the port: 863 scenarios of its own on both the original and the port.
In the last run 11 differed, from the masking of ids and paths or from orders that vary in Node
itself; none was a port defect. Repaired, the first two each with a test that fails without it:

- A logged error was named `Error` where Node says `RangeError` or `SystemError` (`Error::name`). The
  same function names the errors a lease's caller sees; that use has no test of its own.
- A published empty file got a new modification time; libuv's copyFile keeps the source's.
  `fsx::copy_file` now also gives the copy the source's owner and group where allowed (no test).
- It found two lease test files that the unit's list does not name and ported them.
- `capturesPruned` lacked `unmarked`; added, with an assertion in lease_review.

Left as a difference: logged errors carry no `stack`.

## Not done

- The two `git_branch` cases of workspace-lease-switched.test.ts are open: GitBranchTool is in no
  Rust crate yet.
- Nothing was run on macOS: symlinked roots, case-insensitive names and copy behaviour are to be run
  again there.

## Gates, after merging origin/feat/rust-port

With Node 26.15.0: fmt and clippy clean, `cargo test --workspace` 6658 passed, 0 failed; the provider-key
check passes.

- End: Fri Dec 25 18:26:26 UTC 2026
