- Start: Fri Dec 25 03:30:16 UTC 2026

# Unit W4-REC1: daemon, history and identity stores

## Files and lines

| Original (src/) | lines | Port (rust/crates/sb-records/src/) |
| --- | ---: | --- |
| daemon/daemon-storage.ts | 1862 | daemon/daemon_storage.rs, daemon/daemon_storage/ (schema, ledger_repo, wallet_repo, approval_repo, state_repo, notification_repo, history_repo, four .sql files) |
| history/project-history.ts | 429 | history/project_history.rs |
| history/project-history-recorder.ts | 165 | history/project_history_recorder.rs |
| identity/identity-state.ts | 323 | identity/identity_state.rs |
| identity/crash-recovery.ts | 82 | identity/crash_recovery.rs |
| dashboard/metrics.ts | 199 | dashboard/metrics.rs |

`host.rs` holds the clock and the ids. `src/` and `scripts/` are unchanged. The crate is not wired
into the binary.

`DaemonStorage` implements `sb_contracts::traits::SpendLedger`. No lower crate is changed.
Outside the unit's own files: `sb-records/Cargo.toml` (description, the `test-hooks` feature,
dependencies), `lib.rs` (module lines) and `Cargo.lock`.

## Left out ([W4-17])

`getTableNames`, `clearBudgetEntries`, `insertBudgetEntryWithAgent`, `getRecentBudgetEntries` (with
`BudgetRow` and `rowToBudgetEntry`), `getCircuitState`, `deleteCircuitState`,
`pruneTriggerFireHistory`, their statements, and the `digest_state` table.

Proof: `grep -rnwE` for those names over `src` and `scripts`, tests aside, finds their definitions
and one other line: the declaration of `insertBudgetEntryWithAgent` in `BudgetStorageAdapter`
(`src/budget/unified-budget-manager.ts:99`). Nothing calls it. A port of that interface will still
list the method and has no need to. `digest_state` is named nowhere but in its `CREATE TABLE`.

`sumBudgetForTask` is ported as it is (owner list). A database that already holds `digest_state`
opens, and the table is left as it was (`daemon.json`, the `legacy-wallet.db` session).

## Await points

None of the six original files has an `async` function or an `await`, so the port has none either:
every method is a plain `fn`.

## Recorded and replayed

`rust/fixtures/sb-records/W4-REC1/`, recorded with Node 26.15.0. The clock and the random bytes are
pinned (`world.ts`); nothing uses a network.

| Fixture | recorder | cases |
| --- | --- | ---: |
| daemon.json | record-daemon.ts | 21 sessions |
| history.json | record-history.ts | 10 sessions |
| identity.json | record-identity.ts | 12 sessions |
| misc.json (metrics, crash recovery, helpers) | record-misc.ts | 88 |

`legacy-wallet.db`, `legacy-leftover.db` and `legacy-partial.db` are databases of old shapes written
by Node (`record-legacy.ts`); the daemon sessions start from them. `tests/rec1_interop.rs` with
`driver.ts` has Node read what the port wrote, and the port read what Node then wrote.

Held-out inputs: the recorders take `SB_SEED`; recordings made with seeds 1, 777 and 424242 after
the port was written replayed equal (`SB_REC1_FIXTURES` points a test run at them).

## Tests of the original

`rust/fixtures/sb-records/W4-REC1/ported-tests.txt` lists every case with its counterpart or why it
is left: one exercises only the approval queue's own guard (W9), two read the source text of
`src/core/bootstrap.ts`. No case goes with left-out code: the five candidates that call a left-out
method also reach live code and are re-pointed (`daemon_storage_left_out_test.rs`).

Where a counterpart differs in form:

- `getRecentBudgetEntries`, `getTableNames` and `getCircuitState` are gone, so cases that also
  exercise live code read the tables, or `getAllCircuitStates`.
- The case that patches the driver to watch the migration's lock uses the statement hook of
  `sb-sqlite`; the hook is one per process, so it has a test binary of its own.
- `CampaignManager` and `ApprovalQueue` are not on this base: what they hand the recorder stands in
  for them.
- The original checks that `getProjectHistoryStore` returns one object; the port checks that the two
  stores share one clock.
- Arguments the original's tests give the wrong type (a number as an event id) have no counterpart
  in a typed signature.

## Where the port is shaped differently

- `getProjectHistoryStore` returns a new store that shares the storage's high-water mark. The store
  holds nothing else, so only object identity differs.
- The rows of the contract types are closed: a row edited by hand to an unknown urgency reads as
  silent (pruning works on the raw rows), an unknown approval status as expired, an unknown circuit
  state as closed, an unknown fire result as failure. Approval params that are not an object are
  spread (an array by index, a scalar to nothing), items of `delivered_to` that are not text are
  dropped, and a number column that holds no number reads 0. The stores themselves write none of
  these.
- Half a surrogate pair in an error message or in `deliveredTo` reads as U+FFFD: both are Rust
  strings.

## Independent check

A checker that did not write the port compared the originals with it and recorded inputs of its own.
It repaired one difference: a NULL value in `identity_state` now reads as the default of its key.
It re-pointed the five cases above and tightened others.

It removed `ToolCallMetric` and `SessionMetric`, which are not in the [W4-17] list. Proof:
`grep -rn "ToolCallMetric\|SessionMetric" src scripts web-portal/src` finds only their two
declarations (`src/dashboard/metrics.ts:15` and `:22`).

Its held-out inputs, beyond six more seeds of the four recorders:

| Set | result |
| --- | --- |
| daemon, 26 sessions with 3 seeds; history, 6 with 4; metrics and crash recovery, 317 cases | all equal |
| identity, 25 cases | 22 equal at first: one was the NULL value above; two name `home/` as the database, and the recording's world holds that folder while the replay did not. With the replay holding it, all 25 are equal |
| 17 databases (new, old, damaged) through Node and the port | 11 open, with the same contents but for `digest_state`; 6 are refused with the same text |
| 66 odd paths, a locked database | the same outcomes |

## Not done

- macOS was not run.
- A database path whose folder cannot be made although its parent exists (`/proc/nope/x.db`) makes
  `initialize` of either store loop for ever, where Node throws: `make_dirs_with_mode` of
  `sb-log/src/node_fs.rs`, reached through `sb_sqlite::make_dirs`, retries on "not found". The crate
  belongs to another unit and the repair is not an addition, so it is not made here.
- The three cases listed as left above.

## Gates

`origin/feat/rust-port` is merged. The merge broke one initializer: `AppError` had gained `code`
and `spend`; a storage error now carries SQLite's code (`tests/app_error_test.rs`).

On Linux with Node 26.15.0 and the toolchain of `rust-toolchain.toml`, from `rust/`:

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets -- -D warnings`: passes.
- `cargo test --workspace --no-fail-fast`: 1881 passed, 0 failed. One earlier run had one failure
  in `sb-proc`'s `scenario_replay` (a scripted timing case); it passed alone and in the run above,
  and this unit does not touch that crate.

Not run on macOS.

After that run only tests of `sb-records` and this record changed (the identity replay's `home`
folder, the approval case that checks the stored decision). Rerun since: fmt, workspace clippy, and
`cargo test -p sb-records`: 181 passed, 0 failed.

- End: Fri Dec 25 04:59:55 UTC 2026
