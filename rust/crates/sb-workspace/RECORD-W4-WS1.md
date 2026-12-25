- Start: Fri Dec 25 09:44:44 UTC 2026

## Files

Original (lines) and where it went, under `src/`. Line counts are of the original.

The port is 5217 lines under `src/` and 3772 under `tests/`; the originals are counted per file.

| Original | Lines | Port |
| --- | --- | --- |
| `agents/multi/capture-retention.ts` | 110 | `agents/multi/capture_retention.rs` |
| `agents/multi/derived-build-output.ts` | 106 | `agents/multi/derived_build_output.rs` |
| `agents/multi/kept-lease.ts` | 72 | `agents/multi/kept_lease.rs` |
| `agents/multi/lease-code-index.ts` | 265 | `agents/multi/lease_code_index.rs` |
| `agents/multi/lease-commit-ledger.ts` | 51 | `agents/multi/lease_commit_ledger.rs` |
| `agents/multi/lease-commit-list.ts` | 210 | `agents/multi/lease_commit_list.rs` |
| `agents/multi/lease-copy-excludes.ts` | 13 | `agents/multi/lease_copy_excludes.rs` |
| `agents/multi/lease-head-guard.ts` | 76 | `agents/multi/lease_head_guard.rs` |
| `agents/multi/lease-head-log.ts` | 82 | `agents/multi/lease_head_log.rs` |
| `agents/multi/lease-repository-top.ts` | 17 | `agents/multi/lease_repository_top.rs` |
| `agents/multi/lease-seed-revision.ts` | 118 | `agents/multi/lease_seed_revision.rs` |
| `agents/multi/lease-seed-sidecar.ts` | 154 | `agents/multi/lease_seed_sidecar.rs` |
| `agents/multi/lease-submodule-replay.ts` | 128 | `agents/multi/lease_submodule_replay.rs` |
| `agents/multi/system-owned-path.ts` | 222 | `agents/multi/system_owned_path.rs` |
| `agents/multi/workspace-change-review.ts` | 1217 | `agents/multi/workspace_change_review/` (`model`, `store`, `record`, `confinement`, `preview`, `undo`) |
| `agents/multi/workspace-commit-result.ts` | 109 | re-export of `sb_contracts`, which already has the type |
| `agents/unity-editor-lock.ts` | 113 | `agents/unity_editor_lock.rs` |
| `tasks/publication.ts` | 156 | `tasks/publication.rs` |
| `tasks/background-executor-git.ts` | 85 | `tasks/background_executor_git.rs` |

Moved in from later units: `DEFAULT_WORKSPACE_COPY_EXCLUDES` (`workspace-lease-manager.ts`) and
`findModuleTwin` (`orchestrator.ts`). Declared here for W4-WS2: the command runner's types
(`agents/multi/workspace_lease_manager.rs`). New and small: `error.rs`, `fsx.rs`, `re.rs`,
`agents/multi/git.rs`.

No lower crate changed. `rust/Cargo.lock` gained this crate's dependency lines.

## Left out

`projectRelative` of the change review (lines 1214-1217) [W4-27].
`grep -rnw projectRelative src scripts` finds, besides the definition, only parameters of the same
name in `security/system-owned-path.ts` and `security/framework-package-path.ts`: nothing calls it.

## Differences of form

- Paths are `String`. A lone surrogate, which only a hand-edited file can hold, becomes U+FFFD in
  the path-like strings of a commit ledger, seed sidecar or review record; the original keeps it.
  A review record's `leaseId`, `label` and `taskId` are `JsString` and keep it.
- `LeaseBaseline.submodules` is the sidecar's own JSON value, so a list is written back as a list;
  `as_record` reads it as `Object.entries` does.
- `RecordedDecision.raw` keeps a decision object as read, its other keys included.
- `ReviewedChange.bytes_before_hash` says in which order the two keys were built, which the written
  record keeps.
- The environment a command is given is an ordered list; `reflog_env` takes one, so a test needs no
  process variable.
- The editor queue's two module variables are thread-locals (one thread).
- `refuse_renames_to` (undo) exists only with `test-hooks`; it stands in for the original test's
  spy on `rename`.
- A submodule replay's note is a `String` in `sb-contracts`, so half a surrogate pair at the end of
  clipped git words becomes U+FFFD there. Log lines and the undo's `reason` keep it.

## Await points

In each row the two sides have the same number of awaits in the same order. "Call" is an `await` of
an async function, `start(f()).await`; "fs" is a `fs/promises` call, `fsx::io(..).await`; "runner"
awaits the command's own future.

| Function | Original | Port |
| --- | --- | --- |
| `indexPublishedFiles`, `indexRunFileChanges` | call `indexChangedFiles` | same |
| `indexChangedFiles` | `Promise.race` | `race` |
| `updateIndex` | per file: read, `indexFile`; then per gone file: `removeFile` | same (the calls are started, then awaited) |
| `readLeaseBaseline` | `readHead`; `listSubmodulePaths`; `readHead` per submodule | same |
| `listLeaseCommits` | runner for the list; runner per commit | same |
| `preserveLeaseCommits` | `listLeaseCommits`; runner per branch | same; the `try` is an inline future, which adds no turn |
| `hashLeasePaths` | `resolve` per 100; in it `hash`, then `resolve` of each half; `hash` awaits the runner | `resolve_chunk`, `hash_chunk`: same |
| `readCommitDiffs` | runner per commit | same |
| `switchedAway` | runner; `readHeadLog` | same |
| `switchedLeaseRefusal` | `switchedAway`; per submodule `switchedAway`; runner for the branch | same |
| `readHeadLog`, `readHead`, `listSubmodulePaths`, `systemOwnedDeletionReason` | runner | same |
| `allMadeIn` | `readHeadLog` | same |
| `leaseHoldsOnlyItsOwn` | runner; runner; returns `allMadeIn` | same; the returned promise is one `start(..).await` |
| `seededRevision` | `readHead`; runner; returns `readHead` | same |
| `seedHeadVerdict` | `Promise.all` of two runner calls | `try_all` |
| `replaySubmoduleCommits` | `listSubmodulePaths`; runner twelve sites in all, `keepAside` among them | same sites in the same order |
| `hashFile`, `statOrUndefined` | fs | same |
| `resolvesInsideOnDisk` | realpath of the root; realpath of each ancestor | same |
| `previousUsable` | realpath; `Promise.all` of realpaths; `statOrUndefined`; `hashFile` | same |
| `entryPreview` | `resolvesInsideOnDisk`, stat, `stillOurs`, `previousUsable`, `backToPrevious`, `stillOurs`, `backToPrevious` | same |
| `historyPreview` | runner | same |
| `previewRecord` | `entryPreview` per change; `historyPreview` | same |
| `previewUndo` | returns `previewRecord` | same |
| `keepChangesExclusive` | returns `withProjectMutation` | same |
| `captureTarget` | `statOrUndefined`; read | same |
| `keepPublished` | mkdir, write, mkdir, write | same |
| `restoreFile` | inside, capture, keep, mkdir, mkdir, copy, rename; unlink on failure | `put_back` and `restore_file`: same |
| `deleteFile` | inside, capture, keep, rm | `remove_published`: same |
| `rollback` | per step: rm, or mkdir and copy | same |
| `pruneStaging`, `pruneEmptyParents` | rm, rmdir; rmdir per level | same |
| `applyUndo` | `withProjectMutation` (lock, `applyUndoExclusive`); `indexChangedFiles` | same |
| `applyUndoExclusive` | preview; per entry delete or restore; rollback, prune; `update-ref`; rollback, prune; `reset` per 200; empty parents; prune; hash per restored | same; `give_up` is the rollback and prune, not started |
| `withUnityEditorLock` | predecessor with `.catch`; `run` | the predecessor, one `yield_now` for the `.catch`, `run` |
| `gitAtRoot` | `execFile` | same |
| `listIntegrationBranches`, `filesChangedBetween`, `unfinishedOperation` | `gitAtRoot` | same |
| `mergeDeliveredBranch` | `unfinishedOperation`; merge; on failure `unfinishedOperation`, `merge --abort` with `.catch` | same, the `.catch` one `yield_now` |

## Proof

- Recorded from the original (`rust/fixtures/sb-workspace/W4-WS1/record.ts`): `cases.json` and
  `heldout.json` (seed 90210), 3972 cases each. Replay: `tests/replay.rs`. The first held-out file
  (3732 cases) was recorded after the port matched and was equal at the first run.
- The unit's tests are ported by name: `rust/fixtures/sb-workspace/W4-WS1/ported-tests.txt`. Two
  are left, both needing the lease manager.
- What replay found and was repaired: a sidecar's list of submodules was written back as an object;
  a recorded decision lost its other keys.
- What the independent check found and was repaired: file system failures worded unlike Node's (NUL
  in a path, `mkdir`, `rmSync`, a write or `copyFile` failing part-way, `rm` refused); a partial copy
  left behind; half a surrogate pair lost from clipped git words in log lines, and after it from the
  undo's `reason`.
- The `root-git-*` cases run the installed git and hold its words (git 2.43 here), and the cases
  that quote a path with a NUL assume a short temporary folder. Both are in their own test,
  `recorded_cases_with_the_machines_words_replay`. Where macOS says otherwise, record them into
  `cases.macos.json` / `heldout.macos.json`.
- Two tests in `src/fsx.rs` need `/dev/full` or `/proc` and are built on Linux only:
  `a_write_that_fails_names_no_file`, `a_file_that_may_not_be_removed`.
- Left, both needing the lease manager (W4-WS2): the `it.each` "still publishes the work, and
  reports no deletion" (kept lease) and "a crashed run's lease that the next start salvages is in
  code_search as soon as the salvage is over" (lease code index).

Gates on Linux, with `origin/feat/rust-port` merged in: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass;
`npx vitest run src/tests/provider-key-literals.test.ts` passes (3 tests).

## Not done

- macOS: symlinked roots (`/var`, `/private/var`), case-insensitive names and process checks are to
  be run there.
- Two inputs that only a hand-edited seed file holds are not matched: a submodule's baseline is
  looked up among the file's own entries only, and reaches git as its text whatever its type.
- Half a surrogate pair at the end of git's words in a submodule replay note (see above).

- Run on macOS afterwards: 41 cases of the two files hold the system's own answer there (the size of a
  folder, a copy of a folder, a temporary path), recorded with the original. One fault of the port came
  out and is repaired: a folder that is copied is ENOTSUP on macOS, not EISDIR.
- End: Fri Dec 25 11:27:57 UTC 2026
