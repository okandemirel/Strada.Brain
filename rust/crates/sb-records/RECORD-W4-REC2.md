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

Shared helpers of this unit: `re.rs` (regular expressions over UTF-16), `store_error.rs`, `transaction.rs`.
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
| `tasks.json` | `record-tasks.ts` | 47 sessions: task storage and chat work | `tests/tasks_replay.rs` |
| `metrics.json` | `record-metrics.ts` | 30 sessions: storage and recorder | `tests/metrics_replay.rs` |
| `pure.json` | `record-pure.ts` | 1587: test verdict, durations, types, learning | `tests/pure_replay.rs` |
| `legacy-*.db` | `record-legacy.ts` | old schemas, written by Node | the two store replays |
| (live) | `driver.ts` | Node reads and writes what the port wrote | `tests/rec2_interop.rs` |

Held out: the three recorders were run again after the port was written with `SB_SEED` 1, 777 and 424242
into folders outside the repository and replayed with `SB_REC2_FIXTURES`. All matched.

## Tests of the original

Listed by name in `rust/fixtures/sb-records/W4-REC2/ported-tests.txt`.

## Where the port is shaped differently

- A `tasks.status` value the type does not name is read as `failed`.
- `userContent` and attachments are closed types: stored JSON that does not fit gives no `userContent`,
  an attachment of an unknown type is read as a file, a missing name as the empty string.
- `TaskType` is closed, so a type the original would refuse with the table's CHECK error cannot be passed.
- A column holding a value of the wrong type is read as `0` or the empty string; text columns that are
  not well-formed UTF-16 are read lossily.
- Chat work: `read` gives the typed ledger only, and writing it back changes only the changed fields, so
  stored keys the type does not name stay. The kind of a trust row is a string.
- `instinct_ids` of a metric is a JSON value, as stored.
- `ChatWorkStore` is given the database handle. The recorder writes through the `MetricsWriter` trait.
- `test_verdict` has two helpers that build the values in the property order `JSON.stringify` gives.
- `initialize` of a store creates folders with `sb_sqlite::make_dirs`; what `RECORD-W4-REC1.md` says
  about that function under Not done applies here too.

## Independent check

## Not done

## Gates

