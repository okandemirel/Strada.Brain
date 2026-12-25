- Start: Fri Dec 25 10:50:24 UTC 2026

# W4-REC2: task, checkpoint and metrics stores

## Files and lines

| Original | Lines | Port (`rust/crates/sb-records/src`) |
|---|---|---|
| `src/tasks/task-storage.ts` | 731 | `tasks/task_storage.rs`, `tasks/task_storage/{schema.rs, schema.sql, row_codec.rs, task_repository.rs, lineage_repository.rs, retention.rs}` |
| `src/tasks/task-checkpoint-store.ts` | 424 | already ported as `checkpoint_store.rs`; used, not changed |
| `src/tasks/chat-work-store.ts` | 236 | `tasks/chat_work_store.rs`, `tasks/chat_work_store.sql` |
| `src/tasks/test-verdict.ts` | 366 | `tasks/test_verdict.rs` (`TaskRunIntegrity` and `TaskTestVerdict` are `sb-contracts`) |
| `src/metrics/metrics-storage.ts` | 560 | `metrics/metrics_storage.rs`, `metrics/metrics_storage/{schema.rs, schema.sql, task_repo.rs, retrieval_repo.rs, retention.rs, aggregation.rs}` |
| `src/metrics/metrics-recorder.ts` | 191 | `metrics/metrics_recorder.rs` |
| `src/metrics/metrics-types.ts` | 169 | `metrics/metrics_types.rs` |
| `src/metrics/parse-duration.ts` | 69 | `metrics/parse_duration.rs` |
| `src/learning/learning-metrics.ts` | 86 | `learning/learning_metrics.rs` |
| `src/learning/trajectory-replay-match.ts` | 64 | `learning/trajectory_replay_match.rs` |

Shared helpers of this unit: `re.rs` (regular expressions over UTF-16), `store_error.rs`, `transaction.rs`,
`stored.rs` (what JavaScript makes of a stored value of another type).
`Cargo.toml` of this crate gained `sb-values` and `sb-verify`. No lower crate was changed. The crate is not
wired into the binary.

## Left out

- **[W4-33] fold.** The `retentionDays` option of `MetricsStorage` (lines 99-100) is gone; the default,
  90 days, is kept as a constant. Proof: `grep -rn "new MetricsStorage(" src` finds `metrics-cli.ts`,
  `stage-runtime.ts` and `stage-knowledge.ts`, none passing options, and `grep -rn "retentionDays" src
  scripts web-portal/src` finds no caller or test that passes it to this class. The rest of the entry is
  another unit's.
- **[W4-32] not shared.** The connection guard and statement lookup of task-storage are written in its
  own module; `checkpoint_store` is untouched.
- Everything on the owner list is ported as it is.

## Await points

None of the ten originals contains `async` or `await` (`grep -nwE 'async|await'` prints nothing), and no
function of the port is async.

## Recorded and replayed

Fixtures are in `rust/fixtures/sb-records/W4-REC2/`, recorded with Node 26.15.0.

| Fixture | Recorder | Cases | Test |
|---|---|---|---|
| `tasks.json` | `record-tasks.ts` | 48 sessions: task storage and chat work | `tests/tasks_replay.rs` |
| `metrics.json` | `record-metrics.ts` | 31 sessions: storage and recorder | `tests/metrics_replay.rs` |
| `pure.json` | `record-pure.ts` | 1587: test verdict, durations, types, learning | `tests/pure_replay.rs` |
| `legacy-*.db` | `record-legacy.ts` | old schemas, written by Node | the two store replays |
| (live) | `driver.ts` | Node reads and writes what the port wrote | `tests/rec2_interop.rs` |

Held out: the three recorders were run again after the port was written with `SB_SEED` 1, 777 and 424242
into folders outside the repository and replayed with `SB_REC2_FIXTURES`; this was repeated after the fix
round, against the final code. All matched.

## Tests of the original

Listed by name in `rust/fixtures/sb-records/W4-REC2/ported-tests.txt`.

## Where the port is shaped differently

- A `tasks.status` value the type does not name is read as `failed`.
- `userContent` and attachments are closed types: stored JSON that does not fit gives no `userContent`,
  an attachment of an unknown type is read as a file, a missing name as the empty string.
- `TaskType` is closed, so a type the original would refuse with the table's CHECK error cannot be passed.
- A column holding a value of the wrong type is read as `0` or the empty string, or as absent where the
  field is optional; text that is not well-formed UTF-16 is read lossily where the field is a `String`.
  JSON in a blob is parsed as the original parses it, and `chat_task_use.yes` counts when it is truthy.
- Stored JSON no version ever wrote: attachment data that is an object with a `length` gives no
  attachments, and a `length` that is no number in `chat_task_use.paths` counts as `NaN`.
- Chat work: `read` gives the typed ledger only, and writing it back changes only the changed fields, so
  stored keys the type does not name stay. The kind of a trust row is a string.
- A `closed` value stored as a blob is present and equals no state, as in the original; it reads as the
  empty string, not as its bytes (`tests/chat_closed_blob_test.rs`).
- `instinct_ids` of a metric is a JSON value, as stored.
- `TaskEnd` holds the fields `endTask` reads; `iterationBudgetReached`, `continuedAfterBudget` and
  `epochCount`, which its parameter type declares and nothing reads, are not there.
- `ChatWorkStore` is given the database handle. The recorder writes through the `MetricsWriter` trait.
- `test_verdict` has two helpers that build the values in the property order `JSON.stringify` gives.
- `initialize` of a store creates folders with `sb_sqlite::make_dirs`; what `RECORD-W4-REC1.md` says
  about that function under Not done applies here too.

## Independent check

Done by a second agent that did not write the port. The originals and the port were read side by side,
and recorders of its own, kept out of the repository, were run against the original and replayed here,
every step compared and not only the first difference.

Inputs the unit's recorders do not generate:

- Task and chat-work store, 20 sessions: NaN, both infinities, negative zero, fractions and numbers
  past 2^53 as times, limits, cutoffs and sizes; every column but `id` and `status` holding a blob,
  a word, a number, an empty string or NULL; NULL and empty ids; names with NUL, lone surrogates, a byte
  order mark and SQL signs; odd JSON in every JSON column; 400 random base64 texts; 13 old or partial
  schemas (other letter case, a view, untyped columns, missing keys, old chat tables); every method
  after `close`; `initialize` twice.
- Metrics store and recorder, 16 sessions: the same numbers and column types, odd clocks, instinct
  lists of every JSON shape, ties, and 11 old or partial schemas.
- Pure functions, 16,142 cases: test output put together from fragments with every kind of line end
  and space, letters that fold to ASCII, surrogates at the cut points and texts of up to 20,000
  units; durations at the safe-integer edge; replay matches with NaN, infinite and negative options.
- By hand, both stores on twelve paths (a file or a dangling link as folder, a folder as database, a
  file that is no database, `:memory:`, the empty path) and on a database another connection holds.

The pure functions, the paths and the locked database gave no difference. The numbers gave one, not of
this unit: under a clock that is NaN the original's logger throws on a failed write, and `sb-log` does not.
The schemas gave one: a column in other letter case is absent in the original and `0` here.

Found and repaired, each held by the sessions `other column types` (tasks) and `ids in a blob`
(metrics), which fail without the repair:

- JSON kept in a blob (the three JSON columns of a task, a chat ledger, the paths of a use, the instinct
  ids of a metric) was read as absent or empty; the original parses its text. For a ledger, `update`
  then wrote over what was stored.
- An attachment whose stored data is no string lost only its data. The original drops the whole list for
  a number, `true` or a plain object, and reads the bytes of a list or a written-out `Buffer`.
- A `yes` that is no number counted as an approval by trust; the original takes any truthy value as a yes.
- A `closed` value stored as a blob read as not closed (held by `tests/chat_closed_blob_test.rs`).

One fix round after the check: a list inside the stored bytes of an attachment (`[[7]]`) reads as the
original writes it, and the blob `closed` value equals no state.

What still differs comes from the closed and `String` types and is listed under "Where the port is shaped
differently". Nothing was found left out, and no code that nothing needs.

## Not done

- Not run on macOS. No test of this unit is known to print system text there.
- `tests/rec2_interop.rs` needs Node on `PATH`.
- The two `TaskManager.cancel` cases of `cancel-blocked.test.ts` over a stub storage belong to the unit
  that ports `task-manager.ts`; `ported-tests.txt` says which.
- The differences listed under "Where the port is shaped differently", and under a NaN clock `sb-log`
  does not throw where the original's logger does.
- A column written in other letter case reads as `0`; the original does not see it.

## Gates

Run on Linux with Node 26.15.0, after the last merge of `origin/feat/rust-port`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace` | 3677 passed, 0 failed, 4 ignored (none of them in this crate) |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

- End: Fri Dec 25 12:00:47 UTC 2026
