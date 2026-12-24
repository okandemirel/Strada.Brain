# sb-backup port record

Start: Thu Dec 24 20:38:46 UTC 2026
End: Thu Dec 24 22:08:01 UTC 2026

## Files and line counts

| Original | lines |
| --- | ---: |
| src/core/database-backup.ts | 2394 |
| scripts/restore.mjs | 375 |
| total (1766 without blank and comment lines) | 2769 |

| Port, rust/crates/sb-backup/src | lines |
| --- | ---: |
| lib.rs | 28 |
| fs_safety.rs | 305 |
| inventory.rs | 353 |
| sqlite_copy.rs | 111 |
| manifest.rs | 287 |
| run.rs | 434 |
| restore/mod.rs | 170 |
| restore/plan.rs | 372 |
| restore/stage.rs | 177 |
| restore/swap.rs | 240 |
| restore/cli.rs | 510 |
| total (2594 without blank and comment lines) | 2987 |

Before the independent review the port had 2969 lines. The port is longer than the original in
code lines: the calls of node:fs, path.relative and the manifest's JSON are spelled out.

Tests and recorders: 4015 lines of Rust and TypeScript, plus the two fixtures.

Changed outside the crate: sb-values/spool.rs (the two spool names); sb-sqlite (the read-only,
must-exist and backup-destination opens, the failed-open text, binding a blob read from a row,
two error constructors); sb-log/node_fs.rs (mkdir with a mode); the workspace manifest (the
backup feature of rusqlite, sha2 as a workspace dependency). src/ and scripts/ are unchanged.
The crate is not wired into the binary.

## Recorded and replayed

world.ts builds an installation step by step; backup runs runBackupCli, restore runs
scripts/restore.mjs in a child process. Compared: exit code, stdout, stderr, and every file left
(mode, link target, database rows, text or digest). Paths, times, pids, random suffixes and the
digests of files that hold them are normalised the same way on both sides.

- scenarios.json: 77 scenarios, all equal.
- heldout.json: 80 seeded random scenarios made after the port was written, all equal. Three more
  seeds were replayed without being committed.
- The reviewer recorded 137 scenarios of their own and 160 more random ones; the differences
  they showed are repaired and have cases at the end of scenarios.ts, except the two named below.
  The reviewer also compared the order of file calls, a killed process at each of 591 calls and
  1953 injected call errors. That harness is not committed.

Found by held-out inputs and repaired: a link check that swallowed ENOTDIR.

Found by the review and repaired (12): the text of a failed open of a destination; removing a
directory; a failed copy through a dangling link; a full disk while writing the manifest; a NUL in
a manifest path; a second mkdir after a failed one; a row path that is not text; a blob token;
a root label that is an Object.prototype member and listed in roots; database files named
isPrototypeOf and toLocaleString; TMP and TEMP for the unpack folder. Each has a case or test
except the second mkdir (it needs a failure that passes, which needs a fault injector).

## Test counterparts

fixtures/sb-backup/ported-tests.txt: 128 rows. 93 have a counterpart in this crate, 7 (the
exclusion alone) in sb-sqlite, 28 have none, each with its reason:

- tests that run or read scripts/backup.sh wait for the step that ports it;
- the TypeScript source-load test: the port loads no module;
- the LearningStorage and AgentDB cases test how other units open their stores.

The two case-alias tests return early on a case-sensitive file system, as the originals do, so
they assert nothing on the machine used here. Where the original makes a folder unwritable and
the test runs as root, the counterpart uses chattr.

Added: tests/interop.rs, 5 tests (each side restores the other's backup; the exclusion keeps the
other side out, in both orders; each side sees a database the other holds open).

## Broken on purpose

Each run before the review, then reverted; number of tests that failed:
sidecars not moved aside 2, rollback renames nothing back 3, blobs 0644 3, links not folded 14,
climbing paths accepted 2, attached-user check off 3, rows not rebased 4, duplicate
destinations accepted 3.

## Left out, with the proof

| Left out | Why nothing in production reaches it |
| --- | --- |
| backupRuntimeDatabases, restoreRuntimeDatabases | only tests call the first; restore.mjs calls the second only when restoreRuntimeData is missing, and it is not |
| loadDatabaseBackupModule and the `??` fallbacks on its exports | the port is compiled in; every export exists |
| default arguments of listRuntimeDatabases, RUNTIME_DATABASE_FILES | inventory and backup-roots.ts pass all three |
| merging the directories of two roots that are one | only the first candidate, memory, has directories |
| the sidecar filter on discovered names | a name ending .db never matches \.db-(wal\|shm\|journal)$ |
| the missing-digest branches for a staged blob | the manifest reader refuses a blob without one |
| async on backup and restore | the callers are the two command lines, which run nothing beside them |
| isDirectExecution | the binary decides what runs; not wired yet |

Kept although only tests use it: on_staged and maintenance_dir of RestoreOptions, the manifest in
BackupRun, the source, root and relative of a restored file.

## Differences that remain

- A backup runs as one database job: the turns of the event loop between 100-page steps are gone.
- When reading the archive's .sha256 or making the unpack folder fails, the original ends with
  Node's stack trace; the port prints the message. Exit 1 in both.
- The line `restore: using ...` names what the caller passes in, not a module path.
- POSIX only (`cfg(unix)`), as sb_js::path is.

## Gates (debug builds)

| Command | Exit |
| --- | ---: |
| cargo fmt --all --check | 0 |
| cargo clippy -p sb-backup -p sb-sqlite -p sb-values -p sb-log -p sb-grammars --all-targets -- -D warnings | 0 |
| cargo test -p sb-backup -p sb-sqlite -p sb-values -p sb-log (265 passed) | 0 |
| cargo clippy --workspace --all-targets -- -D warnings | 101 |
| cargo test -p sb-grammars --test trees_replay | 101 |

The last two fail the same way on the base commit 67cd927: a useless conversion in
sb-app/tests/front_door.rs, and 4609 of 4692 grammar cases equal. The whole workspace's tests
were not run.

## Not done

- Wiring into the binary; scripts/backup.sh and its tests; backup-roots.ts.
- Windows.
